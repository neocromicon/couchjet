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
    const resources=[];
    function releaseFrom(start){for(const x of resources.splice(start)){gl.deleteFramebuffer(x.f);gl.deleteTexture(x.t);}}
    function texture(w,h,bytes=null,linear=true,red=false) {
        const t=gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D,t);
        gl.texImage2D(gl.TEXTURE_2D,0,red?gl.R8:gl.RGBA8,w,h,0,red?gl.RED:gl.RGBA,gl.UNSIGNED_BYTE,bytes);
        for (const axis of [gl.TEXTURE_WRAP_S,gl.TEXTURE_WRAP_T]) gl.texParameteri(gl.TEXTURE_2D,axis,gl.CLAMP_TO_EDGE);
        for (const filter of [gl.TEXTURE_MIN_FILTER,gl.TEXTURE_MAG_FILTER]) gl.texParameteri(gl.TEXTURE_2D,filter,linear?gl.LINEAR:gl.NEAREST);
        const f=gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER,f);
        gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT0,gl.TEXTURE_2D,t,0);
        if(gl.checkFramebufferStatus(gl.FRAMEBUFFER)!==gl.FRAMEBUFFER_COMPLETE) throw Error('incomplete target');
        const result={t,f,w,h};resources.push(result);return result;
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
    const adaptiveFilter=program('adaptive_filter.frag','#define PERFORMANCE\n#define MATCH_ASSISTED\n#define RESEARCH_MODES\n');
    const selectionFilter=program('adaptive_filter.frag','#define PERFORMANCE\n');
    const cachedFilter=program('adaptive_filter.frag','#define PERFORMANCE\n#define CACHED_ALL\n');
    const adaptiveWarp=program('adaptive_mobile.frag','#define PERFORMANCE\n');
    const matchWithMeta=program('match.frag','#define CROSS\n#define REFINE\n#define MATCH_META\n');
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
    function flowsCoarse(e,l){
      let previous;
      for(let i=2;i>=1;i--){const to=texture(Math.ceil(e[i].w/4),Math.ceil(e[i].h/4),null,false);const inputs=[['earlier',e[i]],['later',l[i]]];if(previous)inputs.push(['coarse',previous]);draw(shaders.match[i],to,inputs,{px:[1/e[i].w,1/e[i].h]});previous=to;}return previous;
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
        const resourceStart=resources.length;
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
        row.algorithms=[];
        // Profile alternatives share the exact same source, flow and analysis.
        const meta=texture(flow.w,flow.h,null,false);
        gl.bindFramebuffer(gl.FRAMEBUFFER,flow.f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT1,gl.TEXTURE_2D,meta.t,0);gl.drawBuffers([gl.COLOR_ATTACHMENT0,gl.COLOR_ATTACHMENT1]);
        // Need the coarse prediction used by the production finest matcher.
        const coarse=flowsCoarse(ep,lp);
        draw(matchWithMeta,flow,[['earlier',ep[0]],['later',lp[0]],['coarse',coarse]],{px:[1/ep[0].w,1/ep[0].h]});
        gl.drawBuffers([gl.COLOR_ATTACHMENT0]);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT1,gl.TEXTURE_2D,null,0);
        for(let strategy=0;strategy<4;strategy++){
          draw(strategy===1?cachedFilter:strategy===0?selectionFilter:adaptiveFilter,filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l],['matcher_meta',meta]],{...common,strategy:[strategy]});
          const masks=texture(flow.w,flow.h),history=texture(flow.w,flow.h);
          draw(analyze[3],masks,[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['history',history]],common);
          const inputs=[['earlier',e],['later',l],['flow',filtered],['masks',masks]];
          draw(adaptive[3],out,inputs,common);const reference=read(out);
          draw(adaptiveWarp,out,inputs,common);const made=read(out);
          check(made.every((x,i)=>Math.abs(x-reference[i])<=1),'conditional warp equivalence '+kind+' '+strategy);
          row.algorithms.push({strategy,mae:mae(made,gt)});
        }
        results.push(row);releaseFrom(resourceStart);
    }
    // Fixed development and held-out parameter/structure cases. Continuous 2x2 sampling
    // supplies endpoint and midpoint ground truth; three consecutive pairs exercise history.
    const corpus=[
      ['slow-pan','development','pan',1.25],['fast-pan','development','pan',22],
      ['subpixel','development','pan',0.65],['thin-fence','development','fence',7],
      ['isoluminant','development','iso',8],['counter-motion','development','layers',9],
      ['validation-pan-negative','validation','pan',-13.5],['validation-pan-medium','validation','pan',5.75],
      ['validation-subpixel-diagonal','validation','diagonal',1.35],['validation-fast-grid','validation','grid',27],
      ['validation-faint-wires','validation','faint',6.5],['validation-diagonal-fence','validation','diagonalFence',11],
      ['validation-vegetation','validation','vegetation',4],['validation-color-luma','validation','iso',-6.25],
      ['validation-repetitive','validation','repetitive',12.5],['validation-three-layers','validation','layers',-14],
      ['validation-disocclusion','validation','reveal',18],['validation-reversal','validation','reverse',10]
    ];
    function continuous(kind,speed,x,y,t){
      const shift=kind==='reverse'?(t<=1.5?speed*t:speed*(3-t)):speed*t;
      let u=x-shift,v=y-(kind==='diagonal'?0.55*shift:0),rgb=background(u,v),id=0,thin=false;
      const periodic=(q,step)=>Math.abs(q-step*Math.round(q/step));
      if(kind==='grid'||kind==='fence'||kind==='diagonalFence'||kind==='faint'||kind==='repetitive'){
        const line=periodic(u-(kind==='diagonalFence'?0.36*y:0),kind==='repetitive'?8:17)<(kind==='faint'?0.65:0.55);
        const cross=(kind==='grid'||kind==='fence')&&periodic(y,23)<0.6;
        if(line||cross){rgb=kind==='faint'?rgb.map(c=>clamp(c+0.07)):[.97,.94,.89];id=1;thin=true;}
      }
      if(kind==='iso'){
        const a=[.9,.2,.3],luma=.2126*a[0]+.7152*a[1]+.0722*a[2],b=[.1,(luma-.2126*.1-.0722*.9)/.7152,.9];
        rgb=(Math.floor(u/9)+Math.floor(y/19))%2===0?a:b;id=rgb===a?0:1;
      }
      if(kind==='vegetation'){
        const bend=4*Math.sin(y*.08+t*1.7)+2*Math.sin(y*.17-t);
        if(periodic(u+bend,15)<0.75&&y>20){rgb=[.15,.42+.1*Math.sin(y),.1];id=1;thin=true;}
      }
      if(kind==='layers'||kind==='reveal'){
        const p=kind==='reveal'?80+speed*t:90-speed*t*1.5;
        if(x>p&&x<p+57&&y>20&&y<125){rgb=[.08,.7+.1*Math.sin(y/3),.2];id=1;}
        if(kind==='layers'&&x>30+speed*t*1.1&&x<70+speed*t*1.1&&y>65&&y<120){rgb=[.9,.1,.25];id=2;}
        if(kind==='layers'&&x>170-speed*t*.4&&x<205-speed*t*.4&&y>32&&y<95){rgb=[.2,.25,.95];id=3;}
      }
      return {rgb,id,thin};
    }
    function renderExtended(kind,speed,t){
      const bytes=new Uint8Array(W*H*4),ids=new Uint8Array(W*H),thin=new Uint8Array(W*H);
      for(let y=0;y<H;y++)for(let x=0;x<W;x++){
        const rgb=[0,0,0];for(const dy of [-.25,.25])for(const dx of [-.25,.25]){const sample=continuous(kind,speed,x+dx,y+dy,t);for(let c=0;c<3;c++)rgb[c]+=sample.rgb[c]*.25;}
        const mid=continuous(kind,speed,x,y,t),i=y*W+x;ids[i]=mid.id;thin[i]=mid.thin?1:0;
        for(let c=0;c<3;c++)bytes[i*4+c]=Math.round(255*rgb[c]);bytes[i*4+3]=255;
      }return {bytes,ids,thin};
    }
    function regionMetrics(made,gt,earlier,later,previous){
      let total=0,n=0,boundary=0,bn=0,thin=0,tn=0,dis=0,dn=0,gradient=0,gn=0,temporal=0,tempn=0;
      for(let y=16;y<H-16;y++)for(let x=16;x<W-16;x++){
        const i=y*W+x;let edge=gt.ids[i]!==gt.ids[i+1]||gt.ids[i]!==gt.ids[i+W];
        for(let c=0;c<3;c++)edge||=Math.abs(gt.bytes[4*i+c]-gt.bytes[4*(i+1)+c])>24||Math.abs(gt.bytes[4*i+c]-gt.bytes[4*(i+W)+c])>24;
        for(let c=0;c<3;c++){
          const at=4*i+c,err=Math.abs(made[at]-gt.bytes[at]);total+=err;n++;
          if(edge){boundary+=err;bn++;gradient+=Math.abs((made[at]-made[at+4])-(gt.bytes[at]-gt.bytes[at+4]));gn++;}
          if(gt.thin[i]){thin+=err;tn++;}
          if(gt.ids[i]===0&&(earlier.ids[i]!==0||later.ids[i]!==0)){dis+=err;dn++;}
          if(previous){temporal+=Math.abs((made[at]-gt.bytes[at])-(previous.made[at]-previous.gt[at]));tempn++;}
        }
      }
      return {mae:total/n,boundary_mae:bn?boundary/bn:null,thin_structure_mae:tn?thin/tn:null,disocclusion_mae:dn?dis/dn:null,edge_gradient_error_proxy:gn?gradient/gn:null,temporal_error_delta_mae:tempn?temporal/tempn:null};
    }
    const extended=[];
    for(const [name,split,kind,speed]of corpus){
      const resourceStart=resources.length;
      const previous=new Map(),historyMasks=new Map();
      for(let pair=0;pair<3;pair++){
        const ea=renderExtended(kind,speed,pair),la=renderExtended(kind,speed,pair+1),gt=renderExtended(kind,speed,pair+.5);
        const e=texture(W,H,ea.bytes),l=texture(W,H,la.bytes),ep=pyramid(e),lp=pyramid(l),flow=flows(ep,lp);
        const filtered=texture(flow.w,flow.h,null,false),out=texture(W,H);
        const common={cell,crop,bounds,pixel:[1/W,1/H],tuning:[1.5,31/255,pair?1:0,0],options:[1,1,1,1],debug_view:[0],refine_enabled:[1]};
        const row={scene:name,split,pair,variants:{}};
        const smooth=texture(flow.w,flow.h);draw(shaders.median,smooth,[['flow',flow]]);
        draw(shaders.original,out,[['earlier',e],['later',l],['flow',smooth],['luma_earlier',ep[0]],['luma_later',lp[0]]],common);
        function record(label){const made=read(out);row.variants[label]=regionMetrics(made,gt,ea,la,previous.get(label));previous.set(label,{made,gt:gt.bytes});return made;}
        record('original');let pplus;
        for(let p=1;p<=4;p++){
          const dims=p===1||p===4?[flow.w,flow.h]:p===2?[W/8,H/8]:[W/4,H/4];
          const masks=texture(...dims),history=historyMasks.get('profile'+p)||texture(...dims);
          draw(filters[p-1],filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],{...common,refine_enabled:[p===4?0:1]});
          if(p===4){const refined=texture(flow.w,flow.h,null,false);draw(refineMobile,refined,[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l]],common);gl.bindFramebuffer(gl.READ_FRAMEBUFFER,refined.f);gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER,filtered.f);gl.blitFramebuffer(0,0,flow.w,flow.h,0,0,flow.w,flow.h,gl.COLOR_BUFFER_BIT,gl.NEAREST);}
          draw(analyze[p-1],masks,[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['history',history]],common);
          draw(adaptive[p-1],out,[['earlier',e],['later',l],['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['masks',masks]],common);
          const made=record(['','performance','balanced','quality','performance_plus'][p]);if(p===4)pplus=made;historyMasks.set('profile'+p,masks);
        }
        const meta=texture(flow.w,flow.h,null,false),coarse=flowsCoarse(ep,lp);
        gl.bindFramebuffer(gl.FRAMEBUFFER,flow.f);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT1,gl.TEXTURE_2D,meta.t,0);gl.drawBuffers([gl.COLOR_ATTACHMENT0,gl.COLOR_ATTACHMENT1]);
        draw(matchWithMeta,flow,[['earlier',ep[0]],['later',lp[0]],['coarse',coarse]],{px:[1/ep[0].w,1/ep[0].h]});gl.drawBuffers([gl.COLOR_ATTACHMENT0]);gl.framebufferTexture2D(gl.FRAMEBUFFER,gl.COLOR_ATTACHMENT1,gl.TEXTURE_2D,null,0);
        for(let strategy=0;strategy<4;strategy++){
          const label=['hierarchical','adaptive_rgb','matcher_assisted','spatial_study'][strategy],masks=texture(flow.w,flow.h),history=historyMasks.get(label)||texture(flow.w,flow.h);
          draw(strategy===1?cachedFilter:strategy===0?selectionFilter:adaptiveFilter,filtered,[['flow',flow],['luma_earlier',ep[0]],['luma_later',lp[0]],['earlier',e],['later',l],['matcher_meta',meta]],{...common,strategy:[strategy]});
          draw(analyze[3],masks,[['flow',filtered],['luma_earlier',ep[0]],['luma_later',lp[0]],['history',history]],common);
          draw(adaptiveWarp,out,[['earlier',e],['later',l],['flow',filtered],['masks',masks]],common);const made=record(label);
          if(strategy===1)check(made.every((x,i)=>Math.abs(x-pplus[i])<=1),'cached production equivalence '+name+' pair '+pair);
          historyMasks.set(label,masks);
        }
        extended.push(row);
      }
      releaseFrom(resourceStart);
    }
    for(let mask=1;mask<16;mask++){
      let defines='#define PERFORMANCE\n#define CACHED_ALL\n';
      for(const [bit,name]of [[1,'NO_OCCLUSION'],[2,'NO_CONFIDENCE'],[4,'NO_EDGE'],[8,'NO_ADAPTIVE']])if(!(mask&bit))defines+='#define '+name+'\n';
      if(!(mask&3))defines+='#define NO_MASK\n';program('adaptive_filter.frag',defines);program('adaptive_filter.frag',defines.replace('#define CACHED_ALL\n',''));program('adaptive_mobile.frag',defines);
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
    document.getElementById('result').textContent=JSON.stringify({extended,metric_notes:"Region masks use known layers and analytic thin geometry; edge-gradient is a double-contour proxy, temporal delta is not motion compensated. Null means no applicable samples.",detectorChecks,renderer:gl.getParameter(gl.RENDERER),note:'Synthetic RGB shader tests; not Android decoder, compositor, or Mali performance. Cuts/reversals are reported, not assumed recoverable from two endpoints.',failures:fail,results});
} catch(e) {document.getElementById('result').textContent=JSON.stringify({error:e.stack,failures:['shader harness']});}
