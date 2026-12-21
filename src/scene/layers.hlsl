// Geometry and constants are supplied by the Rust scene reader. Only this
// built-in shader is compiled. Workshop shaders never execute in the host.
struct Effect {
    float4 data;       // kind, amplitude, speed
    float4 extra;
    float4 mask;       // UV bounds, enabled
    float4 geometry;
};
cbuffer Layer : register(b0) {
    float4 pose;       // center in NDC, half extents before rotation
    float4 orient;     // cos, sin, aspect, seconds
    float4 tint;
    float4 uvInfo;     // clamp inset, sheet offset
    float4 basis;      // frame axes in atlas UV coordinates
    float4 motion;     // phase, flow, ripple, sway
    float4 filterFx;   // pulse, grayscale, brightness, single channel
    float4 emitter, drift, life, forces, lowColor, highColor, spin;
    float4 tumble, gust;
    float4 particle,field,pull,resize[2],osc[3],startRGB,endRGB;
    float4 fxCount;
    Effect chain[8];
};
Texture2D artwork : register(t0);
Texture2D mask0 : register(t1);
Texture2D mask1 : register(t2);
Texture2D mask2 : register(t3);
Texture2D mask3 : register(t4);
Texture2D mask4 : register(t5);
Texture2D mask5 : register(t6);
Texture2D mask6 : register(t7);
Texture2D mask7 : register(t8);
SamplerState linearClamp : register(s0);
struct Varying {
    float4 pos : SV_POSITION;
    float2 uv : TEXCOORD0;
    nointerpolation float4 color : COLOR0;
};
float4 random4(float seed) {
    float4 h=frac(seed*float4(.1353,.2767,.3913,.4289));
    h+=dot(h,h.wxyz+23.57);
    return frac((h+h.yzwx)*h.zwxy);
}
Varying vertex(uint v : SV_VertexID, uint id : SV_InstanceID) {
    Varying o;
    o.uv = float2(v & 1, (v >> 1) & 1);
    float2 xy = o.uv * float2(2, -2) + float2(-1,1);
    o.color=tint;
    if (life.x>0) {
        float seed=id+7.6+spin.w*3.1;
        float4 init=random4(seed);
        float duration=lerp(life.x,life.y,init.x);
        float cycle=orient.w/duration+init.y;
        float phase=frac(cycle), age=phase*duration;
        float4 r=random4(seed+floor(cycle)*137.2);
        float2 offset=lerp(emitter.xy,emitter.zw,r.xy);
        if(spin.z>0) {
            float angle=r.y*6.2831853;
            offset=lerp(emitter.xy,emitter.zw,sqrt(r.x))*float2(cos(angle),sin(angle));
        }
        if(field.w>0){
            float q=frac((id+0.5)/max(1.,field.z));
            offset=field.w>1 ? lerp(emitter.xy,emitter.zw,q) : emitter.zw*float2(cos(q*6.283),sin(q*6.283));
        }
        float2 velocity=lerp(drift.xy,drift.zw,r.zw);
        offset+=velocity*age+0.5*forces.xy*age*age;
        float tumblePhase=init.y*6.2831853;
        if(gust.z>0) {
            float phaseG=age*gust.z+tumblePhase+tumble.w;
            offset+=lerp(gust.x,gust.y,init.w)*float2(sin(phaseG*1.55),0.46*cos(phaseG*2.6));
        }
        if(field.x!=0){
            float a=field.x*age;
            offset=float2(cos(a)*offset.x-sin(a)*offset.y,sin(a)*offset.x+cos(a)*offset.y);
        }
        if(field.y!=0)offset+=float2(sin(age*3+r.y*6),cos(age*5+r.x*6))*field.y*6;
        if(pull.w>0){
            float2 delta=pull.xy-offset;
            float dist=max(length(delta),1.);
            offset+=delta*clamp(pull.z*age*age*0.5/dist,-1.,1.)*saturate(1.-dist/pull.w);
        }
        float angle=lerp(spin.x,spin.y,init.z)*age+lerp(tumble.x,tumble.y,r.x)+0.5*particle.z*age*age;
        float size=lerp(life.z,life.w,pow(init.w,max(1.0,gust.w)));
        [unroll] for(int n=0;n<2;n++) {
            float4 k=resize[n];
            if(k.y>k.x)size*=lerp(k.z,k.w,saturate((phase-k.x)/(k.y-k.x)));
        }
        [unroll] for(int j=0;j<3;j++) {
            float4 k=osc[j];
            if(k.w!=0){
                float a=age*lerp(k.x,k.y,init.x)*6.283+tumblePhase;
                float amp=lerp(k.z,k.w,init.w);
                if(j==0)o.color.a*=saturate(1-amp*(0.5+0.5*sin(a)));
                if(j==1)offset+=float2(sin(a),cos(a*0.83))*amp;
                if(j==2)size*=max(0.,1+amp*sin(a));
            }
        }
        if(particle.x>0){
            float2 dir=velocity+age*forces.xy;
            angle=atan2(-dir.x,dir.y);
            xy.y*=max(1.,min(particle.y,length(dir)*particle.x)/max(0.1,size));
        }
        if(tumble.z>0) xy.x*=0.28+0.72*abs(cos(angle*0.63+tumblePhase));
        float c=cos(angle),s=sin(angle);
        xy=float2(c*xy.x-s*xy.y,s*xy.x+c*xy.y)*size+2*offset;
        o.color*=lerp(lowColor,highColor,random4(seed+14.8));
        if(endRGB.a>startRGB.a)o.color.rgb*=lerp(startRGB.rgb,endRGB.rgb,saturate((phase-startRGB.a)/(endRGB.a-startRGB.a)));
        o.color.a*=saturate(phase/max(forces.z,0.0001))*saturate((1-phase)/max(forces.w,0.0001));
    }
    xy*=pose.zw;
    xy.x *= orient.z;
    float2 rotated = float2(dot(xy, float2(orient.x, -orient.y)), dot(xy,orient.yx));
    rotated.x /= orient.z;
    o.pos = float4(pose.xy + rotated,0,1);
    return o;
}

float4 sample_art(float2 uv) {
    float2 q=clamp(uv,uvInfo.xy,1-uvInfo.xy);
    float4 rgba=artwork.SampleLevel(linearClamp,uvInfo.zw+q.x*basis.xy+q.y*basis.zw,0);
    if(filterFx.w>0.5)rgba.rgb=rgba.rrr;
    return rgba;
}
float4 plain(Varying i) : SV_TARGET {
    float4 col=sample_art(i.uv);
    return col*float4(i.color.rgb*filterFx.z,i.color.a);
}
float mask_value(int index,float2 uv) {
    switch(index){
        case 0:return mask0.SampleLevel(linearClamp,uv,0).r;
        case 1:return mask1.SampleLevel(linearClamp,uv,0).r;
        case 2:return mask2.SampleLevel(linearClamp,uv,0).r;
        case 3:return mask3.SampleLevel(linearClamp,uv,0).r;
        case 4:return mask4.SampleLevel(linearClamp,uv,0).r;
        case 5:return mask5.SampleLevel(linearClamp,uv,0).r;
        case 6:return mask6.SampleLevel(linearClamp,uv,0).r;
        case 7:return mask7.SampleLevel(linearClamp,uv,0).r;
    }
    return 1;
}
float2 turn(float2 p,float a) {
    float sn,cs;
    sincos(a,sn,cs);
    return float2(cs*p.x-sn*p.y,sn*p.x+cs*p.y);
}
float4 pixel(Varying i) : SV_TARGET {
    float2 uv=i.uv;
    if(motion.y!=0)uv+=motion.y*float2(sin(uv.y*16+orient.w),cos(uv.x*12+orient.w*.78));
    float3 gain=filterFx.zzz,light=0;
    float alpha=1,gray=0,blurWeight=0,bloom=0,threshold=0.6;
    float2 radius=0;
    [loop] for(int n=0;n<(int)fxCount.x;n++){
        Effect fx=chain[n];
        float w=fx.mask.z>0.5 ? mask_value(n,i.uv*fx.mask.xy) : 1;
        float a=w*fx.data.y;
        float t=orient.w*fx.data.z;
        float4 k=fx.extra;
        switch((int)fx.data.x){
            case 1:{
                float phase=dot(uv-.5,k.xy)*k.z+t;
                float q=sin(phase);
                uv+=a*sign(q)*pow(abs(q),k.w)*float2(-k.y,k.x);
                break;
            }
            case 2:{
                float2 r=uv-k.xy;
                float dist=max(length(r*float2(k.w,1)),.0001);
                uv+=a*cos(dist*k.z-t)*r/dist;
                break;
            }
            case 3:
                uv+=a*float2(sin(uv.y*16*k.y+t+k.x),cos(uv.x*12*k.y+t*.78));
                break;
            case 4:{
                float phase=(dot(uv,float2(9.5,3.4))+sin(uv.x*k.z)*cos(uv.y*k.z)*3.14)*fx.data.y;
                float2 d=sin(float2(t,-.5*t+.4)+phase)+sin(float2(-.162*t,.042*t)+phase);
                d+=sin(float2(.008*t,.4-.0014*t)+phase);
                if(abs(k.w-1)>0.02) d=sign(d)*pow(abs(d),k.w);
                uv+=w*d*k.xy;
                break;
            }
            case 5:
                uv=lerp(uv,frac(uv*max(k.zw,0.001)+k.xy*t),w);
                break;
            case 6:
            case 7:{
                float angle=k.z+(fx.data.x==6?t:sin(t))*a;
                float2 d=(uv-k.xy)*float2(k.w,1);
                uv=k.xy+turn(d,angle)/float2(k.w,1);
                break;
            }
            case 8:gain*=1+a*sin(t*2);break;
            case 9:alpha*=lerp(1,fx.data.y,w);break;
            case 10:gain*=lerp(float3(1,1,1),k.rgb,a);break;
            case 11:gray=saturate(gray+a);break;
            case 12:gain*=lerp(1,fx.data.y,w);break;
            case 13:{
                float d=max(fx.geometry.z,0.01);
                float pos=frac((dot(i.uv,fx.geometry.xy)+k.w+t)/d)*d;
                float band=saturate(1-abs(pos-0.5)*2/max(fx.geometry.w,0.1));
                light+=k.rgb*a*band*band*(0.3+0.7*band*band);
                break;
            }
            case 14:{
                float2 d=i.uv-k.xy;
                float phase=atan2(d.x,abs(d.y)+0.02)*k.z*6+t*3;
                float shaft=pow(0.5+0.5*sin(phase+0.9*sin(phase*.29)),4);
                light+=a*shaft*float3(1,.96,.85)*saturate(1-length(d)*.8);
                break;
            }
            case 15:radius=max(radius,k.xy);blurWeight=max(blurWeight,a);break;
            case 16:radius=max(radius,k.xy);bloom=max(bloom,a);threshold=k.z;break;
            case 17:uv+=a*sin(t)*clamp((uv-k.xy)*5,-1,1);break;
        }
    }
    float4 col=sample_art(uv);
    if(blurWeight+bloom>0){
        float4 soft=(sample_art(uv+radius)+sample_art(uv-radius)+
                     sample_art(uv+radius*float2(-1,1))+sample_art(uv+radius*float2(1,-1)))*0.25;
        col=lerp(col,soft,saturate(blurWeight));
        light+=bloom*max(0.,soft.rgb-threshold)*soft.a;
    }
    col.rgb=lerp(col.rgb,dot(col.rgb,float3(.2126,.7152,.0722)),gray)*gain+light;
    col.a*=alpha;
    return col*i.color;
}
