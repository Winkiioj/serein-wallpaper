(() => {
    'use strict';
    const config = __SEREIN_CONFIG__;
    // Limit adaptive canvas backing stores, without resizing CSS/layout or
    // touching pages that use explicit texture dimensions.
    const nativeDpr = Object.getOwnPropertyDescriptor(window,'devicePixelRatio');
    if (config.limit > 0 && nativeDpr?.configurable) {
        const original = window.devicePixelRatio || 1;
        const longest = config.limit;
        Object.defineProperty(window,'devicePixelRatio',{configurable:true,get(){
            return Math.min(nativeDpr.get?.call(window) || original,
                longest / Math.max(1,innerWidth,innerHeight));
        }});
    }
    const dispatch = (name, arg) => {
        try { window.wallpaperPropertyListener?.[name]?.(arg); } catch (e) { console.warn(e); }
    };
    const raf = window.requestAnimationFrame.bind(window);
    const cancel = window.cancelAnimationFrame.bind(window);
    const later = window.setTimeout.bind(window);
    const clear = window.clearTimeout.bind(window);
    const queue = new Map();
    const media = new Set();
    const animated = new Set();
    let nextId = 1, pending = false, last = 0, paused = false;
    const interval = 1000 / config.fps;
    let timer, frame;
    function schedule() {
        if (pending || paused || !queue.size) return;
        pending = true;
        // One wake per batch even if several canvases animate in the same document.
        const delay = Math.max(0, interval - (performance.now() - last) - 7);
        timer = later(() => { frame = raf(now => {
            pending = false;
            if (paused) return;
            if (last && now - last < interval - 0.75) return schedule();
            last = now;
            const batch = Array.from(queue.keys());
            for (const id of batch) {
                const cb = queue.get(id);
                queue.delete(id);
                try { if (cb) cb(now); } catch (e) { console.error(e); }
            }
            schedule();
        }); }, delay);
    }
    window.requestAnimationFrame = cb => {
        const id = nextId++;
        queue.set(id, cb);
        schedule();
        return id;
    };
    window.cancelAnimationFrame = id => queue.delete(id);
    window.wallpaperRegisterAudioListener = cb => {
        if (typeof cb === 'function') cb(Array(128).fill(0));
    };
    for (const n of ['Properties','Playback','Timeline','Thumbnail','Status']) {
        window['wallpaperRegisterMedia' + n + 'Listener'] = () => {};
    }
    window.__sereinPause = state => {
        if (state === paused) return;
        paused = state;
        dispatch('setPaused', paused);
        if (paused) {
            clear(timer);
            cancel(frame);
            pending = false;
            for (const el of document.querySelectorAll('audio,video')) {
                if (!el.paused) { media.add(el); el.pause(); }
            }
            for (const anim of document.getAnimations()) {
                if (anim.playState === 'running') { animated.add(anim); anim.pause(); }
            }
        } else {
            for (const el of media) el.play().catch(() => {});
            media.clear();
            for (const anim of animated) anim.play();
            animated.clear();
            schedule();
        }
    };
    window.addEventListener('load', () => later(() => {
        dispatch('applyGeneralProperties', {fps:config.fps});
        dispatch('applyUserProperties', config.properties);
        dispatch('setPaused', paused);
    }, 0), { once: true });
})();
