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
uniform float strategy; // 0 shortlist, 1 cached all, 2 matcher-assisted, 3 robust spatial study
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
 vec2 candidates[5];float scores[5];
 vec4 own=(texture(flow,uv)*255.0-FLOW_ZERO)/FLOW_SCALE;
 vec2 initial=f?own.xy:own.zw;
 float guide=f?texture(luma_earlier,uv).r:texture(luma_later,uv).r;
 float spread=0.0,edge=0.0;
 for(int i=0;i<5;i++){
  vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
  vec4 packed=(texture(flow,p)*255.0-FLOW_ZERO)/FLOW_SCALE;
  candidates[i]=f?packed.xy:packed.zw;
  float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;
  spread=max(spread,length(candidates[i]-initial));edge=max(edge,abs(g-guide));
  scores[i]=cheap(candidates[i],f)+(i==0?0.0:0.002);
#ifndef NO_EDGE
  scores[i]+=0.25*abs(g-guide);
#endif
 }
 int first=1,second=2;
 for(int i=2;i<5;i++)if(scores[i]<scores[first])first=i;
 second=first==1?2:1;
 for(int i=1;i<5;i++)if(i!=first&&scores[i]<scores[second])second=i;
 vec4 meta=texture(matcher_meta,uv);
 float residue=f?meta.r:meta.b,margin=f?meta.g:meta.a;
 bool certain=strategy>1.5&&strategy<2.5&&residue<0.25&&margin>0.06&&spread<0.75&&edge<0.035;
 take(f);
 vec2 best=initial;float least=rgbError(initial,f);
 certain=certain&&least<0.025;
 bool hard=least>0.035||spread>1.0||edge>0.03;
 // Keep actual RGB evidence even for isoluminant surfaces; never choose by luma alone.
 for(int i=1;i<5;i++){
  bool selected=strategy>0.5&&strategy<1.5||i==first||i==second||hard;
  if(strategy>2.5)selected=i==first;
  if(selected&&!certain&&any(notEqual(candidates[i],initial))){
   float score=rgbError(candidates[i],f)+0.002;
#ifndef NO_EDGE
   vec2 p=uv+offsetAt(i)/vec2(textureSize(flow,0));
   float g=f?texture(luma_earlier,p).r:texture(luma_later,p).r;
   score+=0.25*abs(g-guide);
#endif
   if(score<least){least=score;best=candidates[i];}
  }
 }
 // Match the explicit RGBA8 boundary of the reference filter/refine passes.
 best=(clamp(floor(best*FLOW_SCALE+FLOW_ZERO+0.5),0.0,255.0)-FLOW_ZERO)/FLOW_SCALE;
 least=rgbError(best,f);
 // Cached-all retains full refinement. Regional variants only skip a weak residual
 // when both local motion and image structure are smooth; difficult regions keep the cross.
 bool homogeneous=spread<0.25&&edge<0.02&&least<0.045;
 if(refine_enabled>0.5&&least>0.035&&!(strategy!=1.0&&homogeneous)){
  vec2 prediction=best;
  for(int i=1;i<5;i++){
   vec2 candidate=prediction+offsetAt(i);float score=rgbError(candidate,f)+0.002;
   if(score<least){least=score;best=candidate;}
  }
 }
 return best;
#endif
}
void main(){filtered=(vec4(choose(true),choose(false))*FLOW_SCALE+FLOW_ZERO)/255.0;}
