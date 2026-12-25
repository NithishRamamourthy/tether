// Draws an NV12 picture as RGB, assuming BT.709 limited range.

cbuffer Placement : register(b0) {
    float2 origin;       // Top-left of the picture in the target, in pixels.
    float2 scale;        // Source pixels per target pixel.
    float2 visible;      // Source pixels that hold the picture.
    float2 texture_size; // Source texture, including the codec's padding.
};

Texture2DArray<float> luma : register(t0);
Texture2DArray<float2> chroma : register(t1);
SamplerState luma_sampler : register(s0); // Point sampling at 1:1, so text stays exact.
SamplerState chroma_sampler : register(s1);

Texture2D<float4> overlay : register(t2);

// One clockwise triangle that covers the viewport.
float4 vs_main(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 ps_main(float4 position : SV_Position) : SV_Target {
    float2 pixel = (position.xy - origin) * scale;

    // Stay half a texel inside the visible area, so padding never bleeds into the edges.
    float2 y_at = clamp(pixel, 0.5, visible - 0.5);
    // Chroma has half the resolution. Its samples line up with the left pixel of each pair
    // and sit midway between the two rows, which is the default siting for HEVC and AV1.
    float2 c_at = float2(pixel.x * 0.5 + 0.25, pixel.y * 0.5);
    c_at = clamp(c_at, 0.5, ceil(visible * 0.5) - 0.5);

    float y = luma.SampleLevel(luma_sampler, float3(y_at / texture_size, 0), 0);
    float2 c = chroma.SampleLevel(chroma_sampler, float3(c_at / (texture_size * 0.5), 0), 0);

    y = (y * 255.0 - 16.0) / 219.0;
    c = (c * 255.0 - 128.0) / 224.0;
    float3 rgb = float3(
        y + 1.5748 * c.y,
        y - 0.1873 * c.x - 0.4681 * c.y,
        y + 1.8556 * c.x);
    return float4(saturate(rgb), 1);
}

// The viewport is exactly as large as the overlay, so point sampling copies it.
void vs_overlay(uint id : SV_VertexID, out float4 position : SV_Position, out float2 at : AT) {
    at = float2((id << 1) & 2, id & 2);
    position = vs_main(id);
}

float4 ps_overlay(float4 position : SV_Position, float2 at : AT) : SV_Target {
    return overlay.SampleLevel(luma_sampler, at, 0);
}
