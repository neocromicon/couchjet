// Five complete donors with four RGB taps; no 9-element arrays/quadratic medoid.
// REFINE_ONLY is a separately timed, skippable low-resolution refinement pass.
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES earlier;
uniform samplerExternalOES later;
uniform vec4 crop;
uniform vec4 bounds;
uniform sampler2D flow;
uniform sampler2D luma_earlier;
uniform sampler2D luma_later;
uniform vec2 cell;
uniform vec4 options;
uniform float refine_enabled;
in vec2 uv;
out vec4 filtered;
vec2 offsetAt(int i) {
    if(i==1)return vec2(-1,0); if(i==2)return vec2(1,0);
    if(i==3)return vec2(0,-1); if(i==4)return vec2(0,1);
    return vec2(0);
}
float errorAt(vec2 v,bool f) {
    float sum=0.0;
    for(int i=1;i<=4;i++) {
        vec2 p=uv+vec2(float((i-1)%2)*2.0-1.0,float((i-1)/2)*2.0-1.0)*cell;
        vec2 cp=clamp(crop.xy+p*crop.zw,bounds.xy,bounds.zw);
        vec2 cq=clamp(crop.xy+(p+v*cell)*crop.zw,bounds.xy,bounds.zw);
        vec3 a=f?texture(earlier,cp).rgb:texture(later,cp).rgb;
        vec3 b=f?texture(later,cq).rgb:texture(earlier,cq).rgb;
        sum+=dot(abs(a-b),vec3(0.333333));
    }
    return sum*0.25;
}
vec2 choose(bool f) {
    vec4 own=(texture(flow,uv)*255.0-FLOW_ZERO)/FLOW_SCALE;
    vec2 best=f?own.xy:own.zw;
    float least=errorAt(best,f);
#ifndef REFINE_ONLY
    float guide=f?texture(luma_earlier,uv).r:texture(luma_later,uv).r;
    for(int i=1;i<=4;i++) {
        vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
        vec4 packed=(texture(flow,p)*255.0-FLOW_ZERO)/FLOW_SCALE;
        vec2 candidate=f?packed.xy:packed.zw;
        float score=errorAt(candidate,f)+0.002;
#ifndef NO_EDGE
        float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;
        score+=0.25*abs(g-guide);
#endif
        if(score<least){least=score;best=candidate;}
    }
#endif
    // At most a cross refinement, only for a visibly poor correspondence.
    if(refine_enabled>0.5 && least>0.035) {
        vec2 prediction=best;
        for(int i=1;i<=4;i++) {
            vec2 candidate=prediction+offsetAt(i);
            float score=errorAt(candidate,f)+0.002;
            if(score<least){least=score;best=candidate;}
        }
    }
    return best;
}
void main(){filtered=(vec4(choose(true),choose(false))*FLOW_SCALE+FLOW_ZERO)/255.0;}
