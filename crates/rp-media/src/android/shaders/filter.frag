// Edge-guided vector medoid, at the same resolution as Original's median.
// Select whole vector candidates, never a new vector assembled from unrelated axes.
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform sampler2D flow;
uniform sampler2D luma_earlier;
uniform sampler2D luma_later;
uniform vec2 cell;
uniform vec4 options;
uniform samplerExternalOES earlier;
uniform samplerExternalOES later;
uniform vec4 crop;
uniform vec4 bounds;
in vec2 uv;
out vec4 filtered;

float patchError(vec2 v, bool forward) {
    float error = 0.0;
#ifdef PERFORMANCE
    const int taps=2;
#else
    const int taps=4;
#endif
    for (int j=0; j<taps; j++) for (int i=0; i<taps; i++) {
        vec2 tap = (vec2(float(i),float(j))*2.0-float(taps-1))*cell;
        vec2 p=clamp(crop.xy+(uv+tap)*crop.zw,bounds.xy,bounds.zw);
        vec2 q=clamp(crop.xy+(uv+tap+v*cell)*crop.zw,bounds.xy,bounds.zw);
        vec3 a = forward ? texture(earlier,p).rgb : texture(later,p).rgb;
        vec3 b = forward ? texture(later,q).rgb : texture(earlier,q).rgb;
        error += dot(abs(a-b),vec3(0.333333));
    }
    return error/float(taps*taps);
}

vec2 selectVector(bool forward) {
    vec2 grid = vec2(textureSize(flow,0));
    vec2 values[9]; float weights[9];
#ifndef NO_EDGE
    float guide = forward ? texture(luma_earlier,uv).r : texture(luma_later,uv).r;
#endif
    int n=0;
    for(int j=-1;j<=1;j++) for(int i=-1;i<=1;i++) {
        vec2 q=uv+vec2(float(i),float(j))/grid;
        vec4 v=(texture(flow,q)*255.0-FLOW_ZERO)/FLOW_SCALE;
        values[n]=forward?v.xy:v.zw;
#ifndef NO_EDGE
        float g=forward?texture(luma_earlier,q).r:texture(luma_later,q).r;
        weights[n]=options.z>0.5?exp(-abs(g-guide)*32.0):1.0;
#else
        weights[n]=1.0;
#endif
        n++;
    }
    vec2 best=values[4];float least=1e9;
    for(int i=0;i<9;i++) {
        float score=patchError(values[i],forward)*4.0;
        float support=0.0,total=0.0;
        for(int j=0;j<9;j++) {
            support+=weights[j]*min(length(values[i]-values[j]),4.0);
            total+=weights[j];
        }
        score+=0.025*support/max(total,0.001);
        // Stable ties retain the current block.
        if(i==4)score-=0.0001;
        if(score<least){least=score;best=values[i];}
    }
    // The cross-only finest matcher can leave an error in the second axis.
    // Refine the selected donor jointly in x/y, at tiny flow-map resolution.
    vec2 predicted=best;
    least=patchError(best,forward);
    for(int j=-1;j<=1;j++) for(int i=-1;i<=1;i++) {
        vec2 candidate=predicted+vec2(float(i),float(j));
        float score=patchError(candidate,forward)+0.001*float(abs(i)+abs(j));
        if(score<least){least=score;best=candidate;}
    }
    return best;
}

void main() {
    filtered=(vec4(selectVector(true),selectVector(false))*FLOW_SCALE+FLOW_ZERO)/255.0;
}
