use super::*;

/// Exercises the same feature creation, parameter map and evaluation used by
/// the game's present path, without opening a save or installing a graphics proxy.
#[test]
#[ignore = "requires NVIDIA D3D12, NGX and the ANR runtime beside the test executable"]
fn anr_evaluates_on_the_gpu() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, ID3D12DescriptorHeap,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R32_FLOAT,
    };
    let host = crate::host::host().expect("D3D12 device");
    crate::dlss::prepare().expect("initialize NGX");
    assert_eq!(crate::anr::available(), Ok(1));
    let max_count = crate::anr::limit().unwrap();
    eprintln!("ANR reports {}x", max_count + 1);
    let render = [640, 368];
    let output = [1280, 720];
    let color = DXGI_FORMAT_R8G8B8A8_UNORM;
    let tex = |size: [u32; 2], format, state, flags| {
        texture(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: size[0].into(),
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                Flags: flags,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            },
            state,
        )
        .unwrap()
    };
    let inputs = Inputs {
        copies: Arc::new(InputCopies {
            depth: tex(
                render,
                DXGI_FORMAT_R32_FLOAT,
                INPUT_REST,
                D3D12_RESOURCE_FLAG_NONE,
            ),
            vectors: tex(
                render,
                DXGI_FORMAT_R16G16_FLOAT,
                INPUT_REST,
                D3D12_RESOURCE_FLAG_NONE,
            ),
            made_for: [
                (640, 368, DXGI_FORMAT_R32_FLOAT.0),
                (640, 368, DXGI_FORMAT_R16G16_FLOAT.0),
            ],
        }),
        render,
        vectors_size: render,
        vectors_scale: [1.; 2],
        jitter: [0.; 2],
        reset: false,
        planes: [0.1, 1000.],
        fov: 1.,
        depth_inverted: true,
        vectors_jittered: false,
        vectors_at_output: false,
        camera: None,
    };
    let pictures = Pictures {
        kept: tex(
            output,
            color,
            INPUT_REST,
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ),
        generated: (0..max_count)
            .map(|_| {
                tex(
                    output,
                    color,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                )
            })
            .collect(),
        made_for: (output[0], output[1], color.0),
        over: vec![],
        over_for: vec![],
    };
    let identity: M4 = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(i == j)));
    let view = View {
        to_world: identity,
        from_world: identity,
        to_clip: identity,
        from_clip: identity,
        near: 0.1,
        far: 1000.,
        fov: 1.,
        aspect: 16. / 9.,
    };
    let mut feature = None;
    // One independent list per frame; wait before releasing its resources.
    unsafe {
        let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let rtv: ID3D12DescriptorHeap = host
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let handle = rtv.GetCPUDescriptorHandleForHeapStart();
        host.device
            .CreateRenderTargetView(&pictures.kept, None, handle);
        for frame in 1..=3 {
            let allocator: ID3D12CommandAllocator = host
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = host
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .unwrap();
            list.ResourceBarrier(&[transition(
                &pictures.kept,
                INPUT_REST,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )]);
            list.ClearRenderTargetView(handle, &[0.2, 0.65, 0.35, 1.0], None);
            list.ResourceBarrier(&[transition(
                &pictures.kept,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                INPUT_REST,
            )]);
            let feature = feature.get_or_insert_with(|| {
                make_ngx(&list, pictures.made_for, render, Generator::Anr).expect("ANR feature")
            });
            let count = if frame == 3 { max_count } else { 1 };
            let evaluation = Evaluation {
                feature,
                pictures: &pictures,
                inputs: &inputs,
                view: &view,
                clip_to_earlier: single(&identity),
                earlier_to_clip: single(&identity),
                reset: frame == 1,
                count,
                hudless: None,
            };
            for index in 1..=count {
                let result = evaluate(&list, &evaluation, index);
                assert!(succeeded(result), "ANR evaluate: {}", result_text(result));
            }
            list.Close().unwrap();
            host.run_own(&list, &fence, frame).unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            while fence.GetCompletedValue() < frame {
                assert!(Instant::now() < until, "ANR GPU submission timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
            host.device.GetDeviceRemovedReason().unwrap();
        }
        // Read the generated outputs on a subsequent submission, as the pacer does.
        let allocator: ID3D12CommandAllocator = host
            .device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .unwrap();
        let list: ID3D12GraphicsCommandList = host
            .device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
            .unwrap();
        let mut readbacks = Vec::new();
        for output in &pictures.generated {
            list.ResourceBarrier(&[transition(
                output,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            readbacks.push(crate::capture::read_back(&host.device, &list, output).unwrap());
        }
        list.Close().unwrap();
        host.run_own(&list, &fence, 4).unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        while fence.GetCompletedValue() < 4 {
            assert!(Instant::now() < until, "readback timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        host.device.GetDeviceRemovedReason().unwrap();
        for (buffer, footprint) in readbacks {
            let mut data = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut data)).unwrap();
            let offset =
                footprint.Offset as usize + 360 * footprint.Footprint.RowPitch as usize + 640 * 4;
            let rgb = data.cast::<u8>().add(offset).cast::<[u8; 3]>().read();
            buffer.Unmap(0, None);
            assert!(
                rgb.iter()
                    .zip([51, 166, 89])
                    .all(|(v, expected)| v.abs_diff(expected) <= 16),
                "generated pixel: {rgb:?}"
            );
        }
    }
}
