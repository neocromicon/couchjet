// Exact integer reduction of the existing packed detector samples. No frame delay.
precision highp float;
precision highp int;
uniform sampler2D current_samples;
uniform sampler2D reference_samples;
uniform highp usampler2D partial;
uniform float across;
out highp uvec4 sums;
void main(){
 ivec2 origin=ivec2(gl_FragCoord.xy)*8;
 sums=uvec4(0);
#ifdef FIRST
 ivec2 size=textureSize(current_samples,0);
#else
 ivec2 size=textureSize(partial,0);
#endif
 for(int y=0;y<8;y++)for(int x=0;x<8;x++){
  ivec2 p=origin+ivec2(x,y);if(any(greaterThanEqual(p,size)))continue;
#ifdef FIRST
  ivec4 a=ivec4(round(texelFetch(current_samples,p,0)*255.0));
  ivec4 b=ivec4(round(texelFetch(reference_samples,p,0)*255.0));
  ivec4 d=abs(a-b);
  for(int c=0;c<4;c++){if(p.x*4+c<int(across)){sums.r+=uint(d[c]);sums.g+=uint(d[c]>6);}}
#else
  sums+=texelFetch(partial,p,0);
#endif
 }
}
