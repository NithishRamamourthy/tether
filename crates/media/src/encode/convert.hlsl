// Full-range BGRA to limited-range BT.709 NV12, one draw per plane.
// Pixels beyond the source repeat its edge, so padding costs few bits and never bleeds inwards.

Texture2D<float4> source : register(t0);
SamplerState bilinear : register(s0); // Clamped.

static const float3 LUMA = float3(0.2126, 0.7152, 0.0722);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    // One triangle that covers the whole target.
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

float luma(float4 position : SV_Position) : SV_Target {
    uint2 size;
    source.GetDimensions(size.x, size.y);
    float3 rgb = source.Load(int3(min(uint2(position.xy), size - 1), 0)).rgb;
    return (16 + 219 * dot(rgb, LUMA)) / 255;
}

float2 chroma(float4 position : SV_Position) : SV_Target {
    uint2 size;
    source.GetDimensions(size.x, size.y);
    // Chroma sits on the even luma columns and between the rows, HEVC's default siting. Two taps
    // on texel borders give the 1-2-1 horizontal and 1-1 vertical filter.
    float2 left = floor(position.xy) * 2 + float2(0, 1);
    float3 rgb = 0.5 * (source.SampleLevel(bilinear, left / size, 0).rgb
                      + source.SampleLevel(bilinear, (left + float2(1, 0)) / size, 0).rgb);
    float y = dot(rgb, LUMA);
    return (128 + 224 * float2((rgb.b - y) / 1.8556, (rgb.r - y) / 1.5748)) / 255;
}
