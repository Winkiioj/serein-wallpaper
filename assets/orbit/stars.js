const sky = document.querySelector("canvas");
const ctx = sky.getContext("2d");
let speed = 1;
let last = 0;
let clock = 0;
window.wallpaperPropertyListener = {
    applyUserProperties(p) { speed = Number(p.speed?.value ?? 1); },
    setPaused() { last = 0; }
};
const stars = Array.from({length: 84}, () => ({
    x: Math.random(), y: Math.random(), radius: 0.5 + Math.random() * 1.5,
    phase: Math.random() * 6.28, period: 0.5 + Math.random()
}));
function resize() {
    sky.width = Math.min(1280, innerWidth);
    sky.height = Math.round(sky.width * innerHeight / innerWidth);
}
resize();
window.addEventListener('resize',resize);
function draw(now) {
    if (last) clock += Math.min(now - last, 100) * speed * 0.001;
    last = now;
    const {width:w,height:h} = sky;
    ctx.clearRect(0,0,w,h);
    ctx.fillStyle = '#ffebfa';
    for (const s of stars) {
        const x = ((s.x + clock * s.period * 0.001) % 1) * w;
        const y = s.y * h;
        if (Math.hypot(x-w*0.5-Math.max(w,h*16/9)*0.17,y-h*0.5+Math.max(h,w*9/16)*0.04)<Math.max(w,h*16/9)*0.124) continue;
        ctx.globalAlpha = 0.4 + 0.38 * Math.sin(s.phase + s.period * clock);
        ctx.beginPath();ctx.arc(x,y,s.radius,0,Math.PI*2);ctx.fill();
    }
    const t = clock % 8;
    if (t < 1.4) {
        const x = w * (0.63 - t * 0.4), y = h * (0.02 + t * 0.38);
        const streak = ctx.createLinearGradient(x,y,x+120,y-64);
        streak.addColorStop(0,'#fdf1ff');streak.addColorStop(1,'#ccc2ff00');
        ctx.globalAlpha = Math.sin(t / 1.4 * Math.PI);
        ctx.strokeStyle = streak;ctx.lineWidth = 1.6;
        ctx.beginPath();ctx.moveTo(x,y);ctx.lineTo(x+120,y-64);ctx.stroke();
    }
    requestAnimationFrame(draw);
}
requestAnimationFrame(draw);
