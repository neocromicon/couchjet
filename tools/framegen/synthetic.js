// Browser-side GPU integration tests. Ground truth comes from rendering a
// continuous synthetic scene at t=0, 0.5 and 1, never by blending endpoints.
try {
    const canvas = document.createElement('canvas');
    const gl = canvas.getContext('webgl2', {antialias:false, preserveDrawingBuffer:true});
    if (!gl) throw Error('WebGL2 unavailable');
    gl.disable(gl.DITHER);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT,1);
    gl.bindVertexArray(gl.createVertexArray());
    const W=256,H=144;
    const fail=[];
    function check(ok,why) { if (!ok) fail.push(why); }
    function shader(type, source) {
        const s=gl.createShader(type); gl.shaderSource(s,source); gl.compileShader(s);
        if (!gl.getShaderParameter(s,gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(s)+'\n'+source);
        return s;
    }
    function program(name,defines='') {
        let body=sources[name].replace('#extension GL_OES_EGL_image_external_essl3 : require','').replaceAll('samplerExternalOES','sampler2D');
        body=body.replace('// quality.glsl is inserted here by the host.',sources['quality.glsl']);
        const p=gl.createProgram();
        gl.attachShader(p,shader(gl.VERTEX_SHADER,header+sources['quad.vert']));
        gl.attachShader(p,shader(gl.FRAGMENT_SHADER,header+defines+body));
        gl.linkProgram(p);
        if (!gl.getProgramParameter(p,gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
        return p;
    }
    function texture(w,h,bytes=null,linear=true,red=false) {
        const t=gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D,t);
        gl.texImage2D(gl.TEXTURE_2D,0,red?gl.R8:gl.RGBA8,w,h,0,red?gl.RED:gl.RGBA,gl.UNSIGNED_BYTE,bytes);
        for (const axis of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D,axis,gl.CLAMP_TO_EDGE);
        for (const filter of [gl.TEXTURE_MIN_FILTER,gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D,filter,linear?gl.LINEAR:gl.NEAREST);
        const f=gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER,f);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,t,0);
        if(gl.checkFramebufferStatus(gl.FRAMEBUFFER)!==gl.FRAMEBUFFER_COMPLETE) throw Error('incomplete target');
        return {t,f,w,h};
    }
    function draw(p,to,inputs,uniforms={}) {
        gl.useProgram(p);
        inputs.forEach(([name,tex],i)=>{gl.activeTexture(gl.TEXTURE0+i);gl.bindTexture(gl.TEXTURE_2D,tex.t);gl.uniform1i(gl.getUniformLocation(p,name),i);});
        for (const [name,value] of Object.entries({flip:[0],...uniforms})) {
            const loc=gl.getUniformLocation(p,name);
            gl[`uniform${value.length}fv`](loc,value);
        }
        gl.bindFramebuffer(gl.FRAMEBUFFER,to.f); gl.viewport(0,0,to.w,to.h); gl.drawArrays(gl.TRIANGLES,0,3);
        const error=gl.getError(); if(error) throw Error('GL error '+error);
    }
    function read(to) {gl.bindFramebuffer(gl.FRAMEBUFFER,to.f);const out=new Uint8Array(to.w*to.h*4);gl.readPixels(0,0,to.w,to.h,gl.RGBA,gl.UNSIGNED_BYTE,out);return out;}
    const shaders={luma:program('luma.frag'),half:program('half.frag'),median:program('median.frag'),original:program('warp.frag'),
        match:[program('match.frag','#define CROSS\n#define REFINE\n'),program('match.frag','#define RADIUS 1\n#define REFINE\n'),program('match.frag','#define RADIUS 3\n')]};
    const analyze=[1,2,3,4].map(p=>program('analyze.frag',p===4?'#define PERFORMANCE\n':p===1?'#define PERFORMANCE\n':p===3?'#define QUALITY\n':''));
    const adaptive=[1,2,3,4].map(p=>program(p===4?'mobile.frag':'adaptive.frag',p===4?'#define PERFORMANCE\n':p===1?'#define PERFORMANCE\n':p===3?'#define QUALITY\n':''));
    const filters=[1,2,3,4].map(p=>program(p===4?'mobile_filter.frag':'filter.frag',p===4?'#define PERFORMANCE\n':p===1?'#define PERFORMANCE\n':''));
    // All production compile-time feature combinations must compile and link.
    for(let p=1;p<=4;p++)for(let mask=1;mask<16;mask++) {
      let defines=(p===1||p===4)?'#define PERFORMANCE\n':p===3?'#define QUALITY\n':'';
      for(const [bit,name] of [[1,'NO_OCCLUSION'],[2,'NO_CONFIDENCE'],[4,'NO_EDGE'],[8,'NO_ADAPTIVE']])if(!(mask&bit))defines+='#define '+name+'\n';
      if(!(mask&3))defines+='#define NO_MASK\n';
      program('analyze.frag',defines);program(p===4?'mobile_filter.frag':'filter.frag',defines);program(p===4?'mobile.frag':'adaptive.frag',defines);
    }
    const refineMobile=program("mobile_filter.frag","#define PERFORMANCE\n#define REFINE_ONLY\n");
    const crop=[0,0,1,1],bounds=[0.5/W,0.5/H,1-0.5/W,1-0.5/H],cell=[4/W,4/H];
    function pyramid(frame) {
        const result=[];
        for(let i=0,w=W/4,h=H/4;i<3;i++,w=Math.ceil(w/2),h=Math.ceil(h/2)) {
            const to=texture(w,h,null,true,true);
            draw(i?shaders.half:shaders.luma,to,[[i?'finer':'frame',i?result[i-1]:frame]],{crop,bounds,pixel:[1/W,1/H]});result.push(to);
        }return result;
    }
    function flows(e,l) {
        const result=[];
        for(let i=2;i>=0;i--) {
            const to=texture(Math.ceil(e[i].w/4),Math.ceil(e[i].h/4),null,false);
            const inputs=[['earlier',e[i]],['later',l[i]]];if(i<2)inputs.push(['coarse',result[i+1]]);
            draw(shaders.match[i],to,inputs,{px:[1/e[i].w,1/e[i].h]});result[i]=to;
        }return result[0];
    }
    const clamp=v=>Math.max(0,Math.min(1,v));
    function background(x,y) {return [clamp(.4+.18*Math.sin(x/5.3)*Math.cos(y/7.1)+.12*Math.sin((x+2*y)/11.7)),clamp(.45+.2*Math.cos((2*x-y)/17)),clamp(.3+.2*Math.sin((x-y)/9))];}
    function scene(kind,t) {
        const bytes=new Uint8Array(W*H*4);
        for(let y=0;y<H;y++)for(let x=0;x<W;x++){
            let shift=kind==='static'?0:kind==='reverse'?(t<=.5?16*t:16*(1-t)):8*t;
            let u=x-shift,v=y;let rgb=background(u,v);
            if(kind==='grid'||kind==='repetition') {
                const moving=kind==='grid'?x-20*t:u;
                if(((moving%16)+16)%16<2 || y%24<2)rgb=[.95,.95,.9];
            }
            if(kind==='lines' && Math.abs((x-20*t)-(.4*y+60))<1)rgb=[1,.98,.05];
            if(kind==='overlap'||kind==='reveal') {
                const pos=kind==='reveal'?70+24*t:100-16*t;
                if(x>pos&&x<pos+55&&y>20&&y<125)rgb=[.1,.75+.15*Math.sin(y/3),.15];
                if(kind==='overlap'&&x>30+32*t&&x<95+32*t&&y>60&&y<115)rgb=[.9,.15,.25];
            }
            if(kind==='cut'&&t>=.5)rgb=background(x+200,y+100).map(c=>1-c);
            const at=(y*W+x)*4;for(let c=0;c<3;c++)bytes[at+c]=Math.round(255*rgb[c]);bytes[at+3]=255;
        }return bytes;
    }
    function mae(a,b) {let sum=0;for(let y=16;y<H-16;y++)for(let x=16;x<W-16;x++)for(let c=0;c<3;c++)sum+=Math.abs(a[(y*W+x)*4+c]-b[(y*W+x)*4+c]);return sum/((W-32)*(H-32)*3);}
    const results=[];
    for(const kind of ['pan','lines','grid','repetition','overlap','reveal','reverse','static','cut']) {
        const eb=scene(kind,0),lb=scene(kind,1),gt=scene(kind,.5);
        const e=texture(W,H,eb),l=texture(W,H,lb),ep=pyramid(e),lp=pyramid(l),flow=flows(ep,lp);
        const smooth=texture(flow.w,flow.h);draw(shaders.median,smooth,[['flow',flow]]);
        const out=texture(W,H);const common={cell,crop,bounds,pixel:[1/W,1/H],tuning:[1.5,31/255,0,0],options:[1,1,1,1],debug_view:[0],refine_enabled:[1]};
        draw(shaders.original,out,[['earlier',e],['later',l],['flow',smooth],['luma_earlier',ep[0]],['luma_later',lp[0]]],common);
        const original=read(out);
        const filtered=texture(flow.w,flow.h,null,false);
        const row={scene:kind,duplicate_mae:mae(lb,gt),original_mae:mae(original,gt),profiles:[]};
        for(let p=1;p<=4;p++) {
            draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],common);
            if(p===4){
                draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],{...common,refine_enabled:[0]});
                const refined=texture(flow.w,flow.h,null,false);
                draw(refineMobile,refined,[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],common);
                // Copy through a shader to avoid a framebuffer feedback loop.
                gl.bindFramebuffer(gl.READ_FRAMEBUFFER,refined.f);gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,filtered.f);gl.blitFramebuffer(0,0,flow.w,flow.h,0,0,flow.w,flow.h,gl.COLOR_BUFFER_BIT,gl.NEAREST);
            }
            const dims=(p===1||p===4)?[flow.w,flow.h]:p===2?[W/8,H/8]:[W/4,H/4];
            const masks=texture(...dims),history=texture(...dims);
            const ai=[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['history',history]];
            draw(analyze[p-1],masks,ai,common);
            const inputs=[['earlier',e],['later',l],['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['masks',masks]];
            draw(adaptive[p-1],out,inputs,common);const made=read(out);
            check(made.every((v,i)=>i%4!==3||v===255),kind+' alpha');
            if(kind==='static')check(mae(made,gt)<1,'static preservation profile '+p);
            if(kind==='pan')check(mae(made,gt)<row.duplicate_mae,'pan must improve over duplication profile '+p);
            if(['pan','lines','grid','repetition','overlap','reveal'].includes(kind))check(mae(made,gt)<row.original_mae*1.01,'regression against Original: '+kind+' '+p);
            if(kind!=='static'&&kind!=='cut'&&kind!=='reverse')check(mae(made,lb)>.1,'generated image must differ from duplicate '+kind+' '+p);
            row.profiles.push({profile:p,mae:mae(made,gt),difference_from_duplicate:mae(made,lb)});
            if(p===4) {
                draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],{...common,refine_enabled:[0]});
                draw(analyze[p-1],masks,ai,common); draw(adaptive[p-1],out,inputs,common);
                row.profiles[row.profiles.length-1].without_refinement_mae=mae(read(out),gt);
                draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],common);
                draw(analyze[p-1],masks,ai,common);
            }
            if(p===4){
              draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],common);
              draw(analyze[p-1],masks,ai,common);draw(adaptive[p-1],out,inputs,common);
              row.profiles[row.profiles.length-1].fused_refinement_mae=mae(read(out),gt);
            }
            // Compile/run every debug view and every independent feature ablation.
            for(let d=1;d<=5;d++)draw(adaptive[p-1],out,inputs,{...common,debug_view:[d]});
            for(let bit=0;bit<4;bit++) {
                const options=[1,1,1,1];options[bit]=0;
                draw(analyze[p-1],masks,ai,{...common,options});
                draw(adaptive[p-1],out,inputs,{...common,options});
            }
            // Reprojection: a new failure cannot be hidden by high old confidence.
            draw(analyze[p-1],history,[...ai.slice(0,3),['history',masks]],{...common,tuning:[1.5,31/255,1,0]});
            const current=read(masks),temporal=read(history);
            check(temporal.every((v,i)=>i%4>1||v<=current[i]+1),'history cannot increase confidence '+kind+' '+p);
            // Invalid history must never affect a reset pair (e.g. after a cut).
            draw(analyze[p-1],history,[...ai.slice(0,3),['history',masks]],common);
            check(read(history).every((v,i)=>Math.abs(v-current[i])<=1),'history reset '+kind+' '+p);
        }
        results.push(row);
    }
    // Production integer detector reduction, including a partial packed column.
    function integerTarget(w,h){
      const t=gl.createTexture();gl.bindTexture(gl.TEXTURE_2D,t);
      gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA32UI,w,h,0,gl.RGBA_INTEGER,gl.UNSIGNED_INT,null);
      for(const f of [gl.TEXTURE_MIN_FILTER,gl.TEXTURE_MAG_FILTER])gl.texParameteri(gl.TEXTURE_2D,f,gl.NEAREST);
      for(const f of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T])gl.texParameteri(gl.TEXTURE_2D,f,gl.CLAMP_TO_EDGE);
      const f=gl.createFramebuffer();gl.bindFramebuffer(gl.FRAMEBUFFER,f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,t,0);
      check(gl.checkFramebufferStatus(gl.FRAMEBUFFER)===gl.FRAMEBUFFER_COMPLETE,'integer detector framebuffer');return {t,f,w,h};
    }
    const reductionFirst=program('detector_reduce.frag','#define FIRST\n'),reductionNext=program('detector_reduce.frag');
    const detectorChecks=[];
    for(const [across,down] of [[49,7],[480,270],[1,1]]){
      const packed=Math.ceil(across/4),a=new Uint8Array(packed*down*4),b=new Uint8Array(a.length);
      let sum=0,changed=0;
      for(let y=0;y<down;y++)for(let x=0;x<packed*4;x++){let i=y*packed*4+x;a[i]=(i*17+13)%256;b[i]=(i*11+23)%256;if(x<across){let d=Math.abs(a[i]-b[i]);sum+=d;changed+=d>6;}}
      const ta=texture(packed,down,a,false),tb=texture(packed,down,b,false);let w=Math.ceil(packed/8),h=Math.ceil(down/8),last=integerTarget(w,h);
      draw(reductionFirst,last,[['current_samples',ta],['reference_samples',tb]],{across:[across]});
      while(w>1||h>1){w=Math.ceil(w/8);h=Math.ceil(h/8);let next=integerTarget(w,h);draw(reductionNext,next,[['partial',last]]);last=next;}
      const sums=new Uint32Array(4);gl.bindFramebuffer(gl.FRAMEBUFFER,last.f);gl.readPixels(0,0,1,1,gl.RGBA_INTEGER,gl.UNSIGNED_INT,sums);
      check(sums[0]===sum&&sums[1]===changed,'exact integer reduction '+across+'x'+down);detectorChecks.push({across,down,sum:sums[0],changed:sums[1],readback_bytes:16});
    }
    document.getElementById('result').textContent=JSON.stringify({detectorChecks,renderer:gl.getParameter(gl.RENDERER),note:'Synthetic RGB shader tests; not Android decoder, compositor, or Mali performance. Cuts/reversals are reported, not assumed recoverable from two endpoints.',failures:fail,results});
} catch(e) {document.getElementById('result').textContent=JSON.stringify({error:e.stack,failures:['shader harness']});}
