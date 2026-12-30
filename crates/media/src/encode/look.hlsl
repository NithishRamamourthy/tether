// What convert.hlsl cannot do: HDR, and colours in the full resolution.
//
// For the latter the picture is twice as high. Its upper half has the brightness, and the colours
// of every pixel that is on an even column and row. The colours of the others are in the lower
// half: those of odd columns as brightness, blue on the left and red on the right, and those of
// even columns and odd rows as colours. present.hlsl puts them together again.

cbuffer Look : register(b0) {
    uint2 half_size; // Of one half, including the codec's padding.
    bool sharp;
    bool hdr; // The source is linear, where 1 is 80 nits. The result is BT.2020 with PQ, 10-bit.
};

Texture2D<float4> source : register(t0);

static const float3x3 TO_BT2020 = {
    0.627404, 0.329283, 0.043313,
    0.069097, 0.919540, 0.011362,
    0.016391, 0.088013, 0.895595,
};

float4 vertex(uint id : SV_VertexID) : SV_Position {
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

float3 pq(float3 nits) {
    float3 p = pow(saturate(nits / 10000), 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1 + 18.6875 * p), 78.84375);
}

// Brightness from 0 to 1, and both colours from -0.5 to 0.5.
float3 read(int2 at) {
    uint2 size;
    source.GetDimensions(size.x, size.y);
    float3 rgb = source.Load(int3(clamp(at, 0, int2(size) - 1), 0)).rgb;
    if (hdr) {
        rgb = pq(max(mul(TO_BT2020, rgb), 0) * 80);
        float y = dot(rgb, float3(0.2627, 0.6780, 0.0593));
        return float3(y, (rgb.b - y) / 1.8814, (rgb.r - y) / 1.4746);
    }
    float y = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    return float3(y, (rgb.b - y) / 1.8556, (rgb.r - y) / 1.5748);
}

// P010 has its ten bits at the top of sixteen.
float luma_code(float y) {
    return hdr ? round(64 + 876 * y) * 64 / 65535 : (16 + 219 * y) / 255;
}

float2 chroma_code(float2 c) {
    return hdr ? round(512 + 896 * c) * 64 / 65535 : (128 + 224 * c) / 255;
}

float luma(float4 position : SV_Position) : SV_Target {
    int2 at = int2(position.xy);
    int2 size = int2(half_size);
    if (!sharp || at.y < size.y)
        return luma_code(read(at).x);
    bool red = at.x >= size.x / 2;
    int column = red ? at.x - size.x / 2 : at.x;
    float2 c = chroma_code(read(int2(column * 2 + 1, at.y - size.y)).yz);
    return red ? c.y : c.x;
}

float2 chroma(float4 position : SV_Position) : SV_Target {
    int2 at = int2(position.xy);
    if (sharp) {
        int rows = int(half_size.y) / 2;
        int row = at.y < rows ? at.y * 2 : (at.y - rows) * 2 + 1;
        return chroma_code(read(int2(at.x * 2, row)).yz);
    }
    // The same place and filter as in convert.hlsl.
    float2 c = 0;
    for (int row = 0; row < 2; row++) {
        int2 middle = at * 2 + int2(0, row);
        c += read(middle - int2(1, 0)).yz + 2 * read(middle).yz + read(middle + int2(1, 0)).yz;
    }
    return chroma_code(c / 8);
}
