Texture2D<float2> source_vectors : register(t0);
RWTexture2D<float2> corrected_vectors : register(u0);
cbuffer Params : register(b0) {
    row_major float4x4 correction;
    uint2 size;
    float2 source_scale;
};

[numthreads(8, 8, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (any(tid.xy >= size)) return;
    float2 original = source_vectors.Load(int3(tid.xy, 0)) * source_scale;
    float2 current_ndc = (float2(tid.xy) + 0.5) / float2(size) * float2(2, -2) + float2(-1, 1);
    float2 previous_ndc = current_ndc + original / float2(size) * float2(2, -2);
    float3 endpoint = mul(float4(previous_ndc, 1, 0), correction).xyz;
    float2 motion = (endpoint.xy / endpoint.z - current_ndc) * float2(size) * float2(0.5, -0.5);
    corrected_vectors[tid.xy] = abs(endpoint.z) > 0.0001 && all(isfinite(motion)) && all(abs(motion) < 65000) ? motion : original;
}
