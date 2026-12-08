//! Restore the previous camera rotation in the title's motion vectors.
//!
//! The title limits the rotation in its velocity history during rapid camera
//! movement. The resulting vectors point into that adjusted camera, not the
//! previous picture. Reproject their endpoints into the camera of the picture
//! actually presented. This preserves animated-object motion: no depth-based
//! replacement and no assumption that the foreground is static.
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::dlssfg::MotionCamera;
use crate::host::{HostList, transition};

type Matrix = [[f32; 4]; 4];

fn rotation_valid(m: &Matrix) -> bool {
    m.iter().flatten().all(|v| v.is_finite())
        && (0..3).all(|i| {
            (0..3).all(|j| {
                let dot: f32 = (0..3).map(|k| m[i][k] * m[j][k]).sum();
                (dot - f32::from(i == j)).abs() < 0.002
            })
        })
}

/// Row-vector transform of (previous NDC x, y, 1). Translation must match:
/// only then is the endpoint correction independent of the object's depth.
pub(crate) fn correction(
    used: &MotionCamera,
    actual: &Matrix,
    projection: [f32; 2],
) -> Option<Matrix> {
    if !rotation_valid(&used.matrix)
        || !rotation_valid(actual)
        || used
            .projection_scale
            .iter()
            .chain(&projection)
            .any(|v| !v.is_finite() || *v < 0.01 || *v > 100.0)
        || (0..3).any(|i| (used.matrix[3][i] - actual[3][i]).abs() > 0.002)
    {
        return None;
    }
    let from = [
        1.0 / used.projection_scale[0],
        1.0 / used.projection_scale[1],
        -1.0,
    ];
    let to = [projection[0], projection[1], -1.0];
    let mut result = [[0.0; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            let rotation: f64 = (0..3)
                .map(|k| f64::from(used.matrix[i][k]) * f64::from(actual[j][k]))
                .sum();
            result[i][j] = (f64::from(from[i]) * rotation * f64::from(to[j])) as f32;
        }
    }
    result[3][3] = 1.0;
    let different =
        (0..3).any(|i| (0..3).any(|j| (result[i][j] - f32::from(i == j)).abs() > 0.0001));
    different.then_some(result)
}

const SOURCE: &str = include_str!("motion.hlsl");

struct Pipeline {
    root: ID3D12RootSignature,
    state: ID3D12PipelineState,
}

struct Slot {
    texture: ID3D12Resource,
    heap: ID3D12DescriptorHeap,
    size: [u32; 2],
}

static POOL: Mutex<Vec<Arc<Slot>>> = Mutex::new(Vec::new());

#[repr(C)]
struct Constants {
    matrix: Matrix,
    size: [u32; 2],
    scale: [f32; 2],
}

fn pipeline(device: &ID3D12Device) -> Result<&'static Pipeline, String> {
    static PIPELINE: OnceLock<Result<Pipeline, String>> = OnceLock::new();
    PIPELINE
        .get_or_init(|| {
            let ranges = [
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 0,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 1,
                },
            ];
            let params = [
                crate::host::root_param_constants(0, 20),
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: 2,
                            pDescriptorRanges: ranges.as_ptr(),
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC {
                NumParameters: 2,
                pParameters: params.as_ptr(),
                ..Default::default()
            };
            // SAFETY: live descriptions, shader bytecode and COM objects through each call.
            unsafe {
                let mut blob = None;
                D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
                    .map_err(|e| e.to_string())?;
                let blob = blob.ok_or("no motion root signature blob")?;
                let bytes = std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast::<u8>(),
                    blob.GetBufferSize(),
                );
                let root: ID3D12RootSignature = device
                    .CreateRootSignature(0, bytes)
                    .map_err(|e| e.to_string())?;
                let code = crate::host::compile(
                    SOURCE,
                    windows::core::s!("main"),
                    windows::core::s!("cs_5_1"),
                )
                .map_err(|e| e.to_string())?;
                let state = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: code.as_ptr().cast(),
                            BytecodeLength: code.len(),
                        },
                        ..Default::default()
                    })
                    .map_err(|e| e.to_string())?;
                Ok(Pipeline { root, state })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn record(
    list: &HostList,
    vectors: &ID3D12Resource,
    size: [u32; 2],
    scale: [f32; 2],
    matrix: Matrix,
) -> Result<ID3D12Resource, String> {
    let host = crate::host::host().ok_or("no host device")?;
    let device = &host.device;
    let pass = pipeline(device)?;
    // SAFETY: live input texture; its format determines the compatible SRV.
    let source = unsafe { vectors.GetDesc() };
    let format = match source.Format {
        DXGI_FORMAT_R16G16_TYPELESS | DXGI_FORMAT_R16G16_FLOAT => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS | DXGI_FORMAT_R32G32_FLOAT => DXGI_FORMAT_R32G32_FLOAT,
        other => return Err(format!("unsupported motion format {}", other.0)),
    };
    if size.contains(&0)
        || u64::from(size[0]) > source.Width
        || size[1] > source.Height
        || scale.iter().any(|v| !v.is_finite() || *v == 0.0)
    {
        return Err("invalid motion extent or scale".to_owned());
    }
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    pool.retain(|s| s.size == size || Arc::strong_count(s) > 1);
    let slot = if let Some(slot) = pool
        .iter()
        .find(|s| s.size == size && Arc::strong_count(s) == 1)
    {
        slot.clone()
    } else {
        if pool.len() >= 16 {
            return Err("motion corrections still in flight".to_owned());
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let texture = crate::dlssfg::texture(&desc, crate::dlssfg::XEFG_INPUT_STATE)
            .ok_or("motion output allocation")?;
        // SAFETY: plain creation of our two shader-visible descriptors.
        let heap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        }
        .map_err(|e| e.to_string())?;
        let slot = Arc::new(Slot {
            texture,
            heap,
            size,
        });
        pool.push(slot.clone());
        slot
    };
    drop(pool);
    // SAFETY: slot has no prior reader. Its texture and descriptor heap, as well
    // as the caller's input, are retained until this presenter list completes.
    unsafe {
        let cpu = slot.heap.GetCPUDescriptorHandleForHeapStart();
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        device.CreateShaderResourceView(vectors, Some(&srv), cpu);
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R16G16_FLOAT,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        device.CreateUnorderedAccessView(
            &slot.texture,
            None::<&ID3D12Resource>,
            Some(&uav),
            D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu.ptr + step as usize,
            },
        );
        let constants = Constants {
            matrix,
            size,
            scale,
        };
        list.list.ResourceBarrier(&[transition(
            &slot.texture,
            crate::dlssfg::XEFG_INPUT_STATE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        list.list.SetDescriptorHeaps(&[Some(slot.heap.clone())]);
        list.list.SetComputeRootSignature(&pass.root);
        list.list.SetPipelineState(&pass.state);
        list.list
            .SetComputeRoot32BitConstants(0, 20, (&constants as *const Constants).cast(), 0);
        list.list
            .SetComputeRootDescriptorTable(1, slot.heap.GetGPUDescriptorHandleForHeapStart());
        list.list
            .Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        list.list.ResourceBarrier(&[transition(
            &slot.texture,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            crate::dlssfg::XEFG_INPUT_STATE,
        )]);
    }
    let texture = slot.texture.clone();
    list.hold(Box::new(slot));
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn camera(yaw: f32) -> Matrix {
        let (s, c) = yaw.sin_cos();
        [
            [c, 0., s, 0.],
            [0., 1., 0., 0.],
            [-s, 0., c, 0.],
            [12., 7., 4., 1.],
        ]
    }
    fn project(point: [f32; 3], camera: &Matrix, scale: [f32; 2]) -> [f32; 2] {
        let v: [f32; 3] = std::array::from_fn(|j| {
            (0..3)
                .map(|k| (point[k] - camera[3][k]) * camera[j][k])
                .sum()
        });
        [v[0] * scale[0] / -v[2], v[1] * scale[1] / -v[2]]
    }
    #[test]
    fn restores_endpoints_for_independently_moving_near_and_far_objects() {
        let used = MotionCamera {
            matrix: camera(0.1),
            projection_scale: [1.5, 2.4],
        };
        let actual = camera(-0.17);
        let scale = [1.4, 2.5];
        let m = correction(&used, &actual, scale).unwrap();
        for point in [
            [12., 7., -2.],
            [13.2, 8.3, -1.1],
            [-24., 31., -800.],
            [12.1, 6.8, -0.4],
        ] {
            let before = project(point, &used.matrix, used.projection_scale);
            let expected = project(point, &actual, scale);
            let q: [f32; 3] =
                std::array::from_fn(|j| before[0] * m[0][j] + before[1] * m[1][j] + m[2][j]);
            for j in 0..2 {
                assert!((q[j] / q[2] - expected[j]).abs() < 0.00001);
            }
        }
    }
    #[test]
    fn unchanged_camera_and_wrong_history_do_not_get_corrected() {
        let actual = camera(0.3);
        let mut used = MotionCamera {
            matrix: actual,
            projection_scale: [1.5, 2.4],
        };
        assert!(correction(&used, &actual, used.projection_scale).is_none());
        used.matrix = camera(0.1);
        used.matrix[3][0] += 1.0;
        assert!(correction(&used, &actual, used.projection_scale).is_none());
        used.matrix = camera(0.1);
        used.matrix[0][0] = f32::NAN;
        assert!(correction(&used, &actual, used.projection_scale).is_none());
        used.matrix = camera(0.1);
        used.projection_scale[0] = 0.0;
        assert!(correction(&used, &actual, [1.5, 2.4]).is_none());
    }
}
