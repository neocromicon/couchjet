#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES earlier;
uniform samplerExternalOES later;
uniform sampler2D flow;
uniform sampler2D masks;
uniform vec4 crop;
uniform vec4 bounds;
uniform vec2 cell;
uniform vec4 tuning;
uniform float debug_view;
in vec2 uv;
out vec4 color;
vec2 inside(vec2 p){return clamp(crop.xy+p*crop.zw,bounds.xy,bounds.zw);}
void main(){
    vec4 v=(texture(flow,uv)*255.0-FLOW_ZERO)/FLOW_SCALE;
    vec2 e=uv-0.5*v.xy*cell,l=uv-0.5*v.zw*cell;
    e=uv-0.5*((texture(flow,e).xy*255.0-FLOW_ZERO)/FLOW_SCALE)*cell;
    l=uv-0.5*((texture(flow,l).zw*255.0-FLOW_ZERO)/FLOW_SCALE)*cell;
    vec3 a=texture(earlier,inside(e)).rgb,b=texture(later,inside(l)).rgb;
#ifndef NO_MASK
    vec4 me=texture(masks,e),ml=texture(masks,l);
#else
    vec4 me=vec4(1,1,0,0),ml=me;
#endif
    float re=me.r,rl=ml.g;
    float agreement=1.0;
#ifndef NO_CONFIDENCE
    agreement=1.0-smoothstep(tuning.y*0.5,tuning.y*2.0,length(a-b));
#endif
    vec3 made=(a*re+b*rl)/max(re+rl,0.0001);
    if(re+rl<0.0001)made=0.5*(a+b);
    float fallback=0.0;
#ifndef NO_ADAPTIVE
    float trust=max(re,rl)*agreement;
    fallback=1.0-smoothstep(0.1,0.55,trust);
    // Retain a one-sided warp where one source has clear visibility support.
    vec3 donor=mix(a,b,smoothstep(-0.2,0.2,rl-re+0.025));
    made=mix(made,donor,fallback);
    float supported=max(re,rl)*mix(agreement,1.0,smoothstep(0.15,0.65,abs(re-rl)));
    float unwarped=1.0-smoothstep(0.15,0.55,supported);
    if(unwarped>0.0)made=mix(made,texture(later,inside(uv)).rgb,unwarped);
#endif
    if(debug_view==1.0)made=vec3(0.5+v.xy/64.0,0.5);
    if(debug_view==2.0)made=vec3(re,rl,agreement);
    if(debug_view==3.0)made=vec3(ml.a);
    if(debug_view==4.0)made=vec3(me.b,ml.b,0);
    if(debug_view==5.0)made=vec3(fallback);
    color=vec4(made,1);
}
