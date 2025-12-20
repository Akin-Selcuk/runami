const overlay = document.getElementById('video-overlay');
const video = document.getElementById('main-video');
const speedIndicator = document.getElementById('speed-indicator');
const progressBar = document.getElementById('progress-bar');
const progressFilled = document.getElementById('progress-filled');
const controls = document.querySelector('.controls');
const playBtn = document.getElementById('play-btn');
const timeDisplay = document.getElementById('time-display');

// --- 1. STATE VARIABLES ---
let inactivityTimer;
let lastTap = 0;
let holdTimer = null;
let isHolding = false;
let ignoreClick = false; // <--- FIX: Prevents controls from showing after hold

// --- 2. PLAYER CONTROLS ---
function playVideo(url) {
    video.src = url;
    overlay.style.display = 'block';
    video.play();
    resetInactivityTimer();
}

function closePlayer() {
    video.pause();
    video.currentTime = 0;
    video.src = ""; 
    overlay.style.display = 'none';
}

function showControls() {
    controls.classList.remove('hidden');
    document.body.style.cursor = "default";
}

function hideControls() {
    if (!video.paused) {
        controls.classList.add('hidden');
        document.body.style.cursor = "none"; 
    }
}

function resetInactivityTimer() {
    showControls();
    clearTimeout(inactivityTimer);
    inactivityTimer = setTimeout(hideControls, 3000); 
}

// FIX: Only wake controls on mouse move if NOT holding
document.addEventListener('mousemove', () => {
    if (!isHolding) resetInactivityTimer();
});
document.addEventListener('click', resetInactivityTimer);
// FIX: Removed 'touchstart' listener so touching screen doesn't instantly show controls

// --- 3. FORMATTING & UPDATES ---
function formatTime(seconds) {
    const m = Math.floor(seconds / 60);
    const s = Math.floor(seconds % 60);
    return `${m}:${s < 10 ? '0' : ''}${s}`;
}

video.addEventListener('timeupdate', () => {
    const percent = (video.currentTime / video.duration) * 100;
    progressFilled.style.width = `${percent}%`;

    const current = formatTime(video.currentTime);
    const total = formatTime(video.duration || 0);
    timeDisplay.innerText = `${current} / ${total}`;
});

progressBar.addEventListener('click', (e) => {
    const rect = progressBar.getBoundingClientRect();
    const pos = (e.clientX - rect.left) / rect.width;
    video.currentTime = pos * video.duration;
});

function togglePlay() {
    if (video.paused) {
        video.play();
        playBtn.innerText = "❚❚";
        playBtn.classList.add('paused');
        resetInactivityTimer();
    } else {
        video.pause();
        playBtn.innerText = "▶";
        playBtn.classList.remove('paused');
        showControls();
        clearTimeout(inactivityTimer);
    }
}

function setVolume(value) {
    video.volume = value;
}

function toggleFullScreen() {
    if (!document.fullscreenElement) {
        let requestPromise;
        if (overlay.requestFullscreen) {
            requestPromise = overlay.requestFullscreen();
        } else if (overlay.webkitRequestFullscreen) {
            requestPromise = overlay.webkitRequestFullscreen();
        }

        if (requestPromise) {
            requestPromise.then(() => {
                if (screen.orientation && screen.orientation.lock) {
                    screen.orientation.lock('landscape').catch((err) => {
                        console.log("Landscape lock not supported:", err);
                    });
                }
            }).catch((err) => {
                console.log("Fullscreen failed:", err);
            });
        }
    } else {
        if (document.exitFullscreen) {
            document.exitFullscreen();
        } else if (document.webkitExitFullscreen) {
            document.webkitExitFullscreen();
        }
        if (screen.orientation && screen.orientation.unlock) {
            screen.orientation.unlock();
        }
    }
}

overlay.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    return false;
});

// --- 4. GESTURES (HOLD & TAP) ---

const container = document.querySelector('.player-container');

container.addEventListener('mousedown', startHold);
container.addEventListener('touchstart', startHold);
container.addEventListener('mouseup', endHold);
container.addEventListener('touchend', endHold);
container.addEventListener('mouseleave', endHold);

function startHold(e) {
    if (e.type === 'mousedown' && e.button !== 0) return; 
    if(e.target.closest('.controls')) return;

    holdTimer = setTimeout(() => {
        isHolding = true;
        video.playbackRate = 2.0;
        speedIndicator.style.display = 'block';
    }, 500);
}

function endHold() {
    clearTimeout(holdTimer);
    if (isHolding) {
        // FIX: Flag this action so the Click listener ignores it
        ignoreClick = true; 
        
        video.playbackRate = 1.0;
        speedIndicator.style.display = 'none';
        isHolding = false;

        // Reset flag after small delay
        setTimeout(() => { ignoreClick = false; }, 200);
    }
}

container.addEventListener('click', (e) => {
    // FIX: Stop execution if we just finished holding
    if (ignoreClick) return;

    if (e.target.closest('.controls') || e.target.closest('.close-btn')) return;

    const currentTime = new Date().getTime();
    const tapLength = currentTime - lastTap;
    
    if (tapLength < 300 && tapLength > 0) {
        e.preventDefault();
        const width = container.offsetWidth;
        const x = e.clientX;
        
        if (x < width * 0.35) {
            video.currentTime -= 10;
            showToast("⏪ -10s");
        } else if (x > width * 0.65) {
            video.currentTime += 10;
            showToast("⏩ +10s");
        } else {
            toggleFullScreen();
        }
    } else {
        // Single Tap Logic
        if (controls.classList.contains('hidden')) {
            showControls();
            resetInactivityTimer();
        } else {
            hideControls();
        }
    }
    lastTap = currentTime;
});

function showToast(text) {
    speedIndicator.innerText = text;
    speedIndicator.style.display = 'block';
    setTimeout(() => {
        if (!isHolding) speedIndicator.style.display = 'none';
        speedIndicator.innerText = "2x Speed";
    }, 600);
}

// --- 5. SYNC BUTTON STATE ---
video.addEventListener('play', () => {
    playBtn.innerText = "❚❚";
    playBtn.classList.add('paused');
});
video.addEventListener('pause', () => {
    playBtn.innerText = "▶";
    playBtn.classList.remove('paused');
});