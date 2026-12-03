// Whole-vector donors, cached source RGB patch, cheap shortlist and regional refinement.
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES earlier;
uniform samplerExternalOES later;
uniform sampler2D flow;
uniform sampler2D luma_earlier;
uniform sampler2D luma_later;
uniform sampler2D matcher_meta;
uniform vec4 crop;
uniform vec4 bounds;
uniform vec2 cell;
uniform vec4 options;
#ifdef RESEARCH_MODES
uniform float strategy; // 0 shortlist, 2 matcher-assisted, 3 spatial study
#else
const float strategy=0.0;
#endif
uniform float refine_enabled;
in vec2 uv;
out vec4 filtered;
vec3 reference[4];
vec2 offsetAt(int i) {
 if(i==1)return vec2(-1,0);if(i==2)return vec2(1,0);
 if(i==3)return vec2(0,-1);if(i==4)return vec2(0,1);return vec2(0);
}
vec2 inside(vec2 p){return clamp(crop.xy+p*crop.zw,bounds.xy,bounds.zw);}
void take(bool f){
 for(int i=0;i<4;i++){
  vec2 p=uv+vec2(float(i%2)*2.0-1.0,float(i/2)*2.0-1.0)*cell;
  reference[i]=f?texture(earlier,inside(p)).rgb:texture(later,inside(p)).rgb;
 }
}
float rgbError(vec2 v,bool f){
 float sum=0.0;
 for(int i=0;i<4;i++){
  vec2 p=uv+vec2(float(i%2)*2.0-1.0,float(i/2)*2.0-1.0)*cell;
  vec3 b=f?texture(later,inside(p+v*cell)).rgb:texture(earlier,inside(p+v*cell)).rgb;
  sum+=dot(abs(reference[i]-b),vec3(0.333333));
 }
 return sum*0.25;
}
float cheap(vec2 v,bool f){
 float sum=0.0;
 for(int i=0;i<4;i++){
  vec2 p=uv+vec2(float(i%2)*2.0-1.0,float(i/2)*2.0-1.0)*cell;
  float a=f?texture(luma_earlier,p).r:texture(luma_later,p).r;
  float b=f?texture(luma_later,p+v*cell).r:texture(luma_earlier,p+v*cell).r;
  sum+=abs(a-b);
 }
 return sum*0.25;
}
vec2 choose(bool f){
#ifdef CACHED_ALL
 take(f);
 vec4 own=(texture(flow,uv)*255.0-FLOW_ZERO)/FLOW_SCALE;
 vec2 initial=f?own.xy:own.zw,best=initial;
 float least=rgbError(best,f);
 float guide=f?texture(luma_earlier,uv).r:texture(luma_later,uv).r;
 for(int i=1;i<5;i++){
  vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
  vec4 packed=(texture(flow,p)*255.0-FLOW_ZERO)/FLOW_SCALE;
  vec2 candidate=f?packed.xy:packed.zw;
  float score=rgbError(candidate,f)+0.002;
#ifndef NO_EDGE
  float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;score+=0.25*abs(g-guide);
#endif
  if(score<least){least=score;best=candidate;}
 }
 best=(clamp(floor(best*FLOW_SCALE+FLOW_ZERO+0.5),0.0,255.0)-FLOW_ZERO)/FLOW_SCALE;
 least=rgbError(best,f);
 if(refine_enabled>0.5&&least>0.035){vec2 prediction=best;for(int i=1;i<5;i++){vec2 candidate=prediction+offsetAt(i);float score=rgbError(candidate,f)+0.002;if(score<least){least=score;best=candidate;}}}
 return best;
#else
 vec4 own=(texture(flow,uv)*255.0-FLOW_ZERO)/FLOW_SCALE;
 vec2 initial=f?own.xy:own.zw,best=initial;
 float guide=f?texture(luma_earlier,uv).r:texture(luma_later,uv).r;
 float spread=0.0,edge=0.0,firstScore=1e9,secondScore=1e9;
 int first=1,second=2;
 for(int i=1;i<5;i++){
  vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
  vec4 packed=(texture(flow,p)*255.0-FLOW_ZERO)/FLOW_SCALE;
  vec2 candidate=f?packed.xy:packed.zw;
  float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;
  spread=max(spread,length(candidate-initial));edge=max(edge,abs(g-guide));
  float score=cheap(candidate,f)+0.002;
#ifndef NO_EDGE
  score+=0.25*abs(g-guide);
#endif
  if(score<firstScore){second=first;secondScore=firstScore;first=i;firstScore=score;}
  else if(score<secondScore){second=i;secondScore=score;}
 }
 take(f);float least=rgbError(initial,f);
#ifdef MATCH_ASSISTED
 vec4 meta=texture(matcher_meta,uv);float residue=f?meta.r:meta.b,margin=f?meta.g:meta.a;
 bool certain=strategy>1.5&&strategy<2.5&&residue<0.25&&margin>0.06&&spread<0.75&&edge<0.035&&least<0.025;
#else
 bool certain=false;
#endif
 bool hard=least>0.035||spread>1.0||edge>0.03;
 for(int i=1;i<5;i++){
  bool selected=i==first||i==second||hard;
  if(strategy>2.5)selected=i==first;
  if(selected&&!certain){
   vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
   vec4 packed=(texture(flow,p)*255.0-FLOW_ZERO)/FLOW_SCALE;
   vec2 candidate=f?packed.xy:packed.zw;
   if(any(notEqual(candidate,initial))){
    float score=rgbError(candidate,f)+0.002;
#ifndef NO_EDGE
    float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;score+=0.25*abs(g-guide);
#endif
    if(score<least){least=score;best=candidate;}
   }
  }
 }
 best=(clamp(floor(best*FLOW_SCALE+FLOW_ZERO+0.5),0.0,255.0)-FLOW_ZERO)/FLOW_SCALE;
 least=rgbError(best,f);
 bool homogeneous=spread<0.25&&edge<0.02&&least<0.045;
 if(refine_enabled>0.5&&least>0.035&&!homogeneous){
  vec2 prediction=best;
  for(int i=1;i<5;i++){vec2 candidate=prediction+offsetAt(i);float score=rgbError(candidate,f)+0.002;if(score<least){least=score;best=candidate;}}
 }
 return best;
#endif
}
void main(){filtered=(vec4(choose(true),choose(false))*FLOW_SCALE+FLOW_ZERO)/255.0;}
