#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES earlier;
uniform samplerExternalOES later;
uniform sampler2D flow;
uniform sampler2D luma_earlier;
uniform sampler2D luma_later;
uniform sampler2D masks;
uniform vec4 crop;
uniform vec4 bounds;
uniform vec2 cell;
uniform vec2 pixel;
uniform vec4 options;
uniform vec4 tuning;
uniform float debug_view;
in vec2 uv;
out vec4 color;
// quality.glsl is inserted here by the host.

vec2 inside(vec2 p) { return clamp(crop.xy + p * crop.zw, bounds.xy, bounds.zw); }

void main() {
    vec2 f = guided(uv, true), b = guided(uv, false);
    vec2 e = uv - 0.5 * f * cell, l = uv - 0.5 * b * cell;
    f = guided(e, true); b = guided(l, false);
    e = uv - 0.5 * f * cell; l = uv - 0.5 * b * cell;
#ifdef QUALITY
    // Backtrack the optional iteration: discontinuous fields need not converge.
    vec2 nf=guided(e,true), nb=guided(l,false);
    vec2 ne=uv-0.5*nf*cell, nl=uv-0.5*nb*cell;
    vec3 oldDifference=texture(earlier,inside(e)).rgb-texture(later,inside(l)).rgb;
    vec3 newDifference=texture(earlier,inside(ne)).rgb-texture(later,inside(nl)).rgb;
    if(length(newDifference)+0.005<length(oldDifference)) {f=nf;b=nb;e=ne;l=nl;}
#endif
    vec3 ce = texture(earlier, inside(e)).rgb;
    vec3 cl = texture(later, inside(l)).rgb;
#ifndef NO_MASK
    float re = texture(masks, e).r * inFrame(e);
    float rl = texture(masks, l).g * inFrame(l);
#else
    float re=1.0,rl=1.0;
#endif
    // Full-resolution RGB catches chromatic and sub-luma-pixel boundaries.
#ifndef NO_CONFIDENCE
    float photo = max(max(abs(ce.r-cl.r), abs(ce.g-cl.g)), abs(ce.b-cl.b));
    float agreement = options.y > 0.5 ? ramp(photo, tuning.y) : 1.0;
#else
    float agreement=1.0;
#endif
    if (options.x > 0.5) agreement *= ramp(length(f+b), tuning.x);
#ifndef NO_MASK
    float edge = texture(masks,l).a;
#else
    float edge=0.0;
#endif
#ifndef PERFORMANCE
    if (options.z > 0.5) {
        vec3 dx = texture(later, inside(l + vec2(pixel.x,0.0))).rgb - texture(later, inside(l - vec2(pixel.x,0.0))).rgb;
        vec3 dy = texture(later, inside(l + vec2(0.0,pixel.y))).rgb - texture(later, inside(l - vec2(0.0,pixel.y))).rgb;
        edge = max(edge, smoothstep(0.04, 0.3, max(length(dx), length(dy))));
    }
#endif
    vec3 pair = re + rl > 0.0001 ? (ce * re + cl * rl) / (re + rl) : 0.5 * (ce + cl);
    // Smooth winner weights, stable tie bias toward later, retain native detail.
    float winner = smoothstep(-0.2, 0.2, rl - re + 0.025);
    vec3 single = mix(ce, cl, winner);
    float confidence = max(re, rl);
    float fallback = 1.0 - smoothstep(0.15, 0.65, confidence * agreement);
    float fallbackApplied = 0.0;
    vec3 made = pair;
#ifndef NO_ADAPTIVE
    if (options.w > 0.5) {
        // Occlusions use the trusted one-sided warp; contradictory colors choose
        // a donor rather than average two edges into a translucent fence.
        made = mix(pair, single, fallback * mix(0.65, 1.0, edge));
        // A bad round trip may still match coarse luma in a periodic texture.
        // Conflicting full-resolution colors with equally weak donors must not
        // be promoted to a confident one-sided warp.
        float donorSeparation = smoothstep(0.15, 0.65, abs(re-rl));
        float supported = confidence * mix(agreement, 1.0, donorSeparation);
        float unsupported = 1.0 - smoothstep(0.15, 0.55, supported);
        fallbackApplied = max(unsupported, fallback * mix(0.65, 1.0, edge));
        made = mix(made, texture(later, inside(uv)).rgb, unsupported);
    } else {
        // Ablation of adaptive selection: reliability still modulates two-sided warp.
        made = mix(0.5 * (ce + cl), pair, smoothstep(0.0, 0.5, re + rl));
    }
#endif
    if (debug_view == 1.0) made = vec3(0.5 + f / 64.0, 0.5);
    if (debug_view == 2.0) made = vec3(re, rl, agreement);
    if (debug_view == 3.0) made = vec3(edge);
    if (debug_view == 4.0) made = vec3(texture(masks, e).b, texture(masks, l).b, 0.0);
    if (debug_view == 5.0) made = vec3(fallbackApplied);
    color = vec4(made, 1.0);
}
