// Block matching at one luma level, in both directions (crate::motion::search and refine are
// the same on the CPU). One output pixel is one block: its forward vector (where the block of
// the earlier picture is found in the later one) in red and green, its backward vector in blue
// and alpha, in pixels of this level, stored as crate::motion::encode does.
//
// Compiled three ways:
//   RADIUS n     every whole shift up to n around the prediction
//   CROSS        the prediction and the four shifts one pixel from it, then between pixels
//   REFINE       the prediction is the level above's vector, doubled; without it, no motion
precision highp float;

uniform sampler2D earlier;
uniform sampler2D later;
// The vectors of the level above.
uniform sampler2D coarse;
// One pixel of this level, in texture coordinates.
uniform vec2 px;
in vec2 uv;
layout(location=0) out vec4 flow;
#ifdef MATCH_META
layout(location=1) out vec4 match_meta;
vec2 retained;
#endif

// The block being looked for: 4x4 taps two pixels apart, each between four pixels.
float block[16];

void take(sampler2D from) {
    for (int j = 0; j < 4; j++) {
        for (int i = 0; i < 4; i++) {
            vec2 tap = vec2(float(i), float(j)) * 2.0 - 3.0;
            block[j * 4 + i] = texture(from, uv + tap * px).r;
        }
    }
}

float cost(sampler2D other, vec2 shift) {
    float sum = 0.0;
    for (int j = 0; j < 4; j++) {
        for (int i = 0; i < 4; i++) {
            vec2 tap = vec2(float(i), float(j)) * 2.0 - 3.0;
            sum += abs(block[j * 4 + i] - texture(other, uv + (tap + shift) * px).r);
        }
    }
    return sum / 16.0;
}

#ifdef CROSS
// Where between -0.5 and 0.5 a parabola through the costs at -1, 0 and 1 is lowest.
float lowest(float before, float here, float after) {
    float bend = before - 2.0 * here + after;
    return bend > 1e-5 ? clamp(0.5 * (before - after) / bend, -0.5, 0.5) : 0.0;
}
#endif

vec2 search(sampler2D other, vec2 predicted) {
    vec2 best = vec2(0.0);
#ifdef CROSS
    float here = cost(other, predicted);
    float left = cost(other, predicted + vec2(-1.0, 0.0));
    float right = cost(other, predicted + vec2(1.0, 0.0));
    float up = cost(other, predicted + vec2(0.0, -1.0));
    float down = cost(other, predicted + vec2(0.0, 1.0));
    float least = here;
#ifdef MATCH_META
    float runner=1e9;
    float bestRaw=min(here,min(min(left,right),min(up,down)));
    float terms[5]=float[5](here,left,right,up,down);
    bool used=false;
    for(int k=0;k<5;k++){if(!used&&terms[k]==bestRaw){used=true;continue;}runner=min(runner,terms[k]);}
    retained=vec2(bestRaw,max(0.0,runner-bestRaw));
#endif
    bool centre = true;
    if (left + PENALTY < least) { least = left + PENALTY; best = vec2(-1.0, 0.0); centre = false; }
    if (right + PENALTY < least) { least = right + PENALTY; best = vec2(1.0, 0.0); centre = false; }
    if (up + PENALTY < least) { least = up + PENALTY; best = vec2(0.0, -1.0); centre = false; }
    if (down + PENALTY < least) { least = down + PENALTY; best = vec2(0.0, 1.0); centre = false; }
    // Not for a block found exactly: its costs rise in a straight line, not a parabola.
    if (centre && here > EXACT) {
        best = vec2(lowest(left, here, right), lowest(up, here, down));
    }
#else
    float least = 1e9;
    for (int oy = -RADIUS; oy <= RADIUS; oy++) {
        for (int ox = -RADIUS; ox <= RADIUS; ox++) {
            vec2 offset = vec2(float(ox), float(oy));
            float c = cost(other, predicted + offset) + PENALTY * (abs(offset.x) + abs(offset.y));
            if (c < least) {
                least = c;
                best = offset;
            }
        }
    }
#endif
    best += predicted;
#ifdef REFINE
    // No motion at all, when that is at least as good. (Predicted already, it has been tried.)
    if (predicted != vec2(0.0) && cost(other, vec2(0.0)) <= least) {
        best = vec2(0.0);
    }
#endif
    return best;
}

void main() {
    vec4 predicted = vec4(0.0);
#ifdef REFINE
    predicted = (texture(coarse, uv) * 255.0 - FLOW_ZERO) / FLOW_SCALE * 2.0;
#endif
    take(earlier);
    vec2 forward = search(later, predicted.xy);
#ifdef MATCH_META
    vec2 forwardMeta=retained;
#endif
    take(later);
    vec2 backward = search(earlier, predicted.zw);
#ifdef MATCH_META
    match_meta=clamp(vec4(forwardMeta,retained)*vec4(8,16,8,16),0.0,1.0);
#endif
    flow = (vec4(forward, backward) * FLOW_SCALE + FLOW_ZERO) / 255.0;
}
