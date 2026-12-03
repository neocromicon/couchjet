precision highp float;
uniform sampler2D flow;
uniform sampler2D luma_earlier;
uniform sampler2D luma_later;
uniform sampler2D history;
uniform vec2 cell;
uniform vec4 options; // occlusion, confidence, edges, adaptive
uniform vec4 tuning; // consistency threshold, photometric threshold, history valid, unused
in vec2 uv;
out vec4 mask;
// quality.glsl is inserted here by the host.

float reliability(vec2 p, bool forward, out float occlusion) {
    vec2 v = guided(p, forward);
    vec2 q = p + v * cell;
    // Transport the inverse vector to the correspondence, rather than adding
    // the two directions at the same image coordinate as Original does.
#ifndef NO_OCCLUSION
    vec2 inverse = guided(q, !forward);
    float fb = length(v + inverse);
    float visible = inFrame(q) * ramp(fb, tuning.x + 0.05 * length(v));
    occlusion = 1.0 - visible;
#else
    float visible=1.0; occlusion=0.0;
#endif
#ifndef NO_CONFIDENCE
    float a = forward ? texture(luma_earlier, p).r : texture(luma_later, p).r;
    float b = forward ? texture(luma_later, q).r : texture(luma_earlier, q).r;
    float confidence = ramp(abs(a - b), tuning.y);
    if (options.y > 0.5) {
        // Competing correspondences detect a flat/repetitive matching minimum.
        // Evaluate both image axes, without another search pass or texture.
        float alternative = 1.0;
        for (int axis = 0; axis < 2; axis++) {
            vec2 d = axis == 0 ? vec2(2.0, 0.0) : vec2(0.0, 2.0);
            float b0 = forward ? texture(luma_later, q + d * cell).r : texture(luma_earlier, q + d * cell).r;
            float b1 = forward ? texture(luma_later, q - d * cell).r : texture(luma_earlier, q - d * cell).r;
            alternative = min(alternative, min(abs(a - b0), abs(a - b1)));
        }
        float uniqueness = smoothstep(0.0, 0.04, alternative - abs(a - b));
        // Aperture ambiguity alone never rejects a good round trip completely.
        confidence *= mix(0.6, 1.0, uniqueness);
        vec2 neighbor = guided(p + vec2(cell.x * 4.0, 0.0), forward);
        confidence *= mix(0.6, 1.0, ramp(length(v - neighbor), tuning.x * 2.0));
    } else { confidence = 1.0; }
 #else
    float confidence=1.0;
#endif
    return confidence * (options.x > 0.5 ? visible : 1.0);
}

void main() {
    float of, ob;
    float f = reliability(uv, true, of);
    float b = reliability(uv, false, ob);
    if (tuning.z > 0.5) {
        vec2 back = guided(uv, false);
        float hf = texture(history, uv).g;
        float hb = texture(history, uv + back * cell).g;
        // Immediate rejection, slow recovery. History can never hide new failures.
        f = min(f, mix(f, hf, 0.25));
        b = min(b, mix(b, hb, 0.25));
    }
#ifndef NO_EDGE
    vec2 dx = vec2(cell.x, 0.0), dy = vec2(0.0, cell.y);
    float edge = length(vec2(texture(luma_later, uv + dx).r - texture(luma_later, uv - dx).r,
                             texture(luma_later, uv + dy).r - texture(luma_later, uv - dy).r));
    float edgeMask=smoothstep(0.02,0.2,edge);
#else
    float edgeMask=0.0;
#endif
    mask = vec4(f,b,max(of,ob),edgeMask);
}
