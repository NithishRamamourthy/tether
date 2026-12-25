// Turns a sideways desktop image upright. Every pixel is copied exactly.

Texture2D<float4> source : register(t0);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    // One triangle that covers the whole target.
    return float4(id == 1 ? 3 : -1, id == 2 ? -3 : 1, 0, 1);
}

uint2 last_pixel() {
    uint2 size;
    source.GetDimensions(size.x, size.y);
    return size - 1;
}

float4 turn90(float4 position : SV_Position) : SV_Target {
    uint2 at = uint2(position.xy);
    return source.Load(int3(at.y, last_pixel().y - at.x, 0));
}

float4 turn180(float4 position : SV_Position) : SV_Target {
    return source.Load(int3(last_pixel() - uint2(position.xy), 0));
}

float4 turn270(float4 position : SV_Position) : SV_Target {
    uint2 at = uint2(position.xy);
    return source.Load(int3(last_pixel().x - at.y, at.x, 0));
}
