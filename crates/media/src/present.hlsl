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

// Everything below is for pictures from encode/look.hlsl.

cbuffer Kind : register(b1) {
    int2 half_size;  // Of each half, if the picture is made of two.
    bool sharp;
    bool hdr;        // The picture is BT.2020 with PQ, 10-bit.
    bool hdr_target; // So is the window. Never without `hdr`.
    int3 unused;
};

// The brightness of white on the desktop, in nits. The usual setting of Windows is close to it.
static const float WHITE = 203;

static const float3x3 TO_BT709 = {
     1.660491, -0.587641, -0.072850,
    -0.124550,  1.132900, -0.008349,
    -0.018151, -0.100579,  1.118730,
};
static const float3x3 TO_BT2020 = {
    0.627404, 0.329283, 0.043313,
    0.069097, 0.919540, 0.011362,
    0.016391, 0.088013, 0.895595,
};

float3 pq(float3 nits) {
    float3 p = pow(saturate(nits / 10000), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1 + 18.6875 * p), 78.84375);
}

float3 nits(float3 pq) {
    float3 p = pow(saturate(pq), 1 / 78.84375);
    return 10000 * pow(max(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p), 1 / 0.1593017578125);
}

float3 rgb_of(float y, float2 c) {
    if (hdr) {
        // Ten bits, at the top of sixteen.
        y = (y * 65535 / 64 - 64) / 876;
        c = (c * 65535 / 64 - 512) / 896;
        return saturate(float3(
            y + 1.4746 * c.y,
            y - 0.164553 * c.x - 0.571353 * c.y,
            y + 1.8814 * c.x));
    }
    y = (y * 255 - 16) / 219;
    c = (c * 255 - 128) / 224;
    return saturate(float3(
        y + 1.5748 * c.y,
        y - 0.1873 * c.x - 0.4681 * c.y,
        y + 1.8556 * c.x));
}

// One pixel of a picture that is made of two halves.
float3 sharp_at(int2 at) {
    at = clamp(at, 0, int2(visible) - 1);
    float2 c;
    if (at.x & 1) {
        int2 place = int2(at.x / 2, half_size.y + at.y);
        c.x = luma.Load(int4(place, 0, 0));
        c.y = luma.Load(int4(place + int2(half_size.x / 2, 0), 0, 0));
    } else {
        c = chroma.Load(int4(at.x / 2, at.y / 2 + ((at.y & 1) ? half_size.y / 2 : 0), 0, 0));
    }
    return rgb_of(luma.Load(int4(at, 0, 0)), c);
}

float4 ps_look(float4 position : SV_Position) : SV_Target {
    float2 pixel = (position.xy - origin) * scale;
    float3 rgb;
    if (sharp) {
        float2 corner = floor(pixel - 0.5);
        float2 part = pixel - 0.5 - corner;
        int2 at = int2(corner);
        rgb = lerp(lerp(sharp_at(at), sharp_at(at + int2(1, 0)), part.x),
                   lerp(sharp_at(at + int2(0, 1)), sharp_at(at + int2(1, 1)), part.x), part.y);
    } else {
        // As in ps_main.
        float2 y_at = clamp(pixel, 0.5, visible - 0.5);
        float2 c_at = float2(pixel.x * 0.5 + 0.25, pixel.y * 0.5);
        c_at = clamp(c_at, 0.5, ceil(visible * 0.5) - 0.5);
        rgb = rgb_of(luma.SampleLevel(luma_sampler, float3(y_at / texture_size, 0), 0),
                     chroma.SampleLevel(chroma_sampler, float3(c_at / (texture_size * 0.5), 0), 0));
    }
    if (hdr && !hdr_target) {
        // For a moment at most, when the window's display stops showing HDR. So whatever is
        // brighter than white becomes white.
        rgb = pow(saturate(mul(TO_BT709, nits(rgb)) / WHITE), 1 / 2.2);
    }
    return float4(rgb, 1);
}

float4 ps_overlay_hdr(float4 position : SV_Position, float2 at : AT) : SV_Target {
    float4 color = overlay.SampleLevel(luma_sampler, at, 0);
    float3 rgb = color.rgb / max(color.a, 0.001);
    return float4(pq(mul(TO_BT2020, pow(saturate(rgb), 2.2)) * WHITE) * color.a, color.a);
}
