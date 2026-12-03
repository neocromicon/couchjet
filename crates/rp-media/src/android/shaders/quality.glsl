// Shared by source-space analysis and full-resolution reconstruction. Flow is sampled
// with NEAREST; interpolate vector candidates only within the same luma boundary.
vec4 decodeFlow(vec2 p) {
    return (texture(flow, p) * 255.0 - FLOW_ZERO) / FLOW_SCALE;
}

float ramp(float x, float threshold) {
    return 1.0 - smoothstep(threshold * 0.5, threshold * 2.0, x);
}

float inFrame(vec2 p) {
    return float(all(greaterThanEqual(p, vec2(0.0))) && all(lessThanEqual(p, vec2(1.0))));
}

vec2 guided(vec2 p, bool forward) {
#if defined(PERFORMANCE) || defined(NO_EDGE)
    // The RGB/edge-guided medoid already selected a whole donor vector.
    // Nearest sampling avoids crossing object boundaries and keeps this profile
    // to one flow fetch per lookup instead of a four-donor luma gather.
    return forward ? decodeFlow(p).xy : decodeFlow(p).zw;
#else
    if (options.z < 0.5) {
        return forward ? decodeFlow(p).xy : decodeFlow(p).zw;
    }
    vec2 grid = vec2(textureSize(flow, 0));
    vec2 base = floor(p * grid - 0.5);
    vec2 part = fract(p * grid - 0.5);
    float guide = forward ? texture(luma_earlier, p).r : texture(luma_later, p).r;
    vec2 sum = vec2(0.0);
    float total = 0.0;
    for (int j = 0; j < 2; j++) {
        for (int i = 0; i < 2; i++) {
            vec2 q = (base + vec2(float(i), float(j)) + 0.5) / grid;
            float value = forward ? texture(luma_earlier, q).r : texture(luma_later, q).r;
            // A positive floor keeps the normalization safe; no component-wise median
            // invents a vector from two different moving objects.
            float weight = (i == 0 ? 1.0 - part.x : part.x) * (j == 0 ? 1.0 - part.y : part.y);
            weight *= exp(-abs(value - guide) * 48.0) + 0.001;
            vec4 v = decodeFlow(q);
            sum += weight * (forward ? v.xy : v.zw);
            total += weight;
        }
    }
    return sum / max(total, 0.00001);
#endif
}
