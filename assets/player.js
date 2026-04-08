const overlay = document.getElementById('video-overlay');
const video = document.getElementById('main-video');
const speedIndicator = document.getElementById('speed-indicator');
const progressBar = document.getElementById('progress-bar');
const progressFilled = document.getElementById('progress-filled');
const controls = document.querySelector('.controls');
const playBtn = document.getElementById('play-btn');
const timeDisplay = document.getElementById('time-display');

let inactivityTimer;
let lastTap = 0;
let holdTimer = null;
let isHolding = false;
let ignoreClick = false;
let lastProgressSaveMs = 0;

const normalizeProgressKey =
    typeof window.normalizeProgressKey === 'function'
        ? window.normalizeProgressKey
        : function(url) {
            try {
                return new URL(url, window.location.origin).pathname;
            } catch (e) {
                return url;
            }
        };

if (typeof window.normalizeProgressKey !== 'function') {
    window.normalizeProgressKey = normalizeProgressKey;
}

// Episode navigation
let episodes = [];
let currentEpisodeIndex = -1;

// Initialize episodes from DOM
function initEpisodes() {
    const episodeLinks = document.querySelectorAll('.episode-link');
    episodes = Array.from(episodeLinks).map(el => ({
        url: el.getAttribute('data-url'),
        name: el.querySelector('.file-name').textContent
    }));

    episodeLinks.forEach(el => {
        el.addEventListener('click', () => {
            const url = el.getAttribute('data-url');
            if (url) {
                playVideo(url);
            }
        });
    });
}

// Resume playback - get saved position
function getSavedPosition(url) {
    try {
        const saved = localStorage.getItem('runami_progress');
        if (saved) {
            const data = JSON.parse(saved);
            const key = normalizeProgressKey(url);
            return data[key] || data[url] || 0;
        }
    } catch (e) {
        console.warn('Failed to read playback progress:', e);
    }
    return 0;
}

// Resume playback - save position
function savePosition(url, time, duration) {
    try {
        const saved = localStorage.getItem('runami_progress') || '{}';
        const data = JSON.parse(saved);
        const key = normalizeProgressKey(url);
        // Only save if more than 10 seconds in and not near the end
        if (time > 10 && time < duration - 30) {
            data[key] = time;
        } else if (time >= duration - 30) {
            // Near the end, remove saved position (completed)
            delete data[key];
            delete data[url];
        }
        localStorage.setItem('runami_progress', JSON.stringify(data));
    } catch (e) {
        console.warn('Failed to save playback progress:', e);
    }
}

function playVideo(url) {
    currentEpisodeIndex = episodes.findIndex(ep => ep.url === url);
    video.src = url;
    overlay.style.display = 'block';
    lastProgressSaveMs = 0;
    
    // Check for saved position
    const savedTime = getSavedPosition(url);
    if (savedTime > 10) {
        showResumePrompt(savedTime);
    } else {
        video.play();
    }
    
    updateNavButtons();
    resetInactivityTimer();
}

function showResumePrompt(savedTime) {
    const resumePrompt = document.getElementById('resume-prompt');
    const resumeTime = document.getElementById('resume-time');
    resumeTime.textContent = formatTime(savedTime);
    resumePrompt.style.display = 'flex';
}

function resumeVideo() {
    const savedTime = getSavedPosition(video.src);
    video.currentTime = savedTime;
    video.play();
    document.getElementById('resume-prompt').style.display = 'none';
}

function startFromBeginning() {
    video.currentTime = 0;
    video.play();
    document.getElementById('resume-prompt').style.display = 'none';
}

function updateNavButtons() {
    const prevBtn = document.getElementById('prev-btn');
    const nextBtn = document.getElementById('next-btn');
    
    if (prevBtn) prevBtn.style.opacity = currentEpisodeIndex > 0 ? '1' : '0.3';
    if (nextBtn) nextBtn.style.opacity = currentEpisodeIndex < episodes.length - 1 ? '1' : '0.3';
}

function playPrevious() {
    if (currentEpisodeIndex > 0) {
        playVideo(episodes[currentEpisodeIndex - 1].url);
        showToast("⏮ Previous");
    }
}

function playNext() {
    if (currentEpisodeIndex < episodes.length - 1) {
        playVideo(episodes[currentEpisodeIndex + 1].url);
        showToast("⏭ Next");
    }
}

function closePlayer() {
    // Save position before closing
    if (video.src && video.duration) {
        savePosition(video.src, video.currentTime, video.duration);
    }
    video.pause();
    video.currentTime = 0;
    video.src = ""; 
    overlay.style.display = 'none';
    document.getElementById('resume-prompt').style.display = 'none';
    clearTimeout(inactivityTimer);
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

document.addEventListener('mousemove', () => {
    if (!isHolding) resetInactivityTimer();
});
document.addEventListener('click', resetInactivityTimer);

function formatTime(seconds) {
    const m = Math.floor(seconds / 60);
    const s = Math.floor(seconds % 60);
    return `${m}:${s < 10 ? '0' : ''}${s}`;
}

video.addEventListener('timeupdate', () => {
    const duration = Number.isFinite(video.duration) && video.duration > 0 ? video.duration : 0;
    const percent = duration > 0 ? (video.currentTime / duration) * 100 : 0;
    progressFilled.style.width = `${percent}%`;

    const current = formatTime(video.currentTime);
    const total = formatTime(duration);
    timeDisplay.innerText = `${current} / ${total}`;
    
    // Save at most every 5 seconds to avoid high-frequency localStorage writes
    const now = Date.now();
    if (video.src && duration > 0 && now - lastProgressSaveMs >= 5000) {
        savePosition(video.src, video.currentTime, video.duration);
        lastProgressSaveMs = now;
    }
});

// Auto-play next episode when current one ends
video.addEventListener('ended', () => {
    if (currentEpisodeIndex < episodes.length - 1) {
        const endedSrc = video.currentSrc || video.src;
        showToast("⏭ Next episode in 5s...");
        setTimeout(() => {
            const currentSrc = video.currentSrc || video.src;
            if (video.ended && currentSrc === endedSrc) playNext();
        }, 5000);
    }
});

progressBar.addEventListener('click', (e) => {
    if (!Number.isFinite(video.duration) || video.duration <= 0) return;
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
    const parsed = Number.parseFloat(value);
    if (!Number.isFinite(parsed)) return;
    video.volume = Math.max(0, Math.min(1, parsed));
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
        ignoreClick = true; 
        
        video.playbackRate = 1.0;
        speedIndicator.style.display = 'none';
        isHolding = false;

        // Reset flag after small delay
        setTimeout(() => { ignoreClick = false; }, 200);
    }
}

container.addEventListener('click', (e) => {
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

video.addEventListener('play', () => {
    playBtn.innerText = "❚❚";
    playBtn.classList.add('paused');
});
video.addEventListener('pause', () => {
    playBtn.innerText = "▶";
    playBtn.classList.remove('paused');
});

// Keyboard shortcuts
document.addEventListener('keydown', (e) => {
    // Only handle if overlay is visible
    if (overlay.style.display !== 'block') return;
    
    // Don't handle if typing in an input
    if (e.target.tagName === 'INPUT') return;
    
    switch(e.key.toLowerCase()) {
        case ' ':
        case 'k':
            e.preventDefault();
            togglePlay();
            break;
        case 'f':
            e.preventDefault();
            toggleFullScreen();
            break;
        case 'arrowleft':
            e.preventDefault();
            video.currentTime -= 10;
            showToast("⏪ -10s");
            break;
        case 'arrowright':
            e.preventDefault();
            video.currentTime += 10;
            showToast("⏩ +10s");
            break;
        case 'arrowup':
            e.preventDefault();
            video.volume = Math.min(1, video.volume + 0.1);
            showToast(`🔊 ${Math.round(video.volume * 100)}%`);
            break;
        case 'arrowdown':
            e.preventDefault();
            video.volume = Math.max(0, video.volume - 0.1);
            showToast(`🔊 ${Math.round(video.volume * 100)}%`);
            break;
        case 'j':
            e.preventDefault();
            video.currentTime -= 10;
            showToast("⏪ -10s");
            break;
        case 'l':
            e.preventDefault();
            video.currentTime += 10;
            showToast("⏩ +10s");
            break;
        case 'm':
            e.preventDefault();
            video.muted = !video.muted;
            showToast(video.muted ? "🔇 Muted" : "🔊 Unmuted");
            break;
        case 'n':
            e.preventDefault();
            playNext();
            break;
        case 'p':
            e.preventDefault();
            playPrevious();
            break;
        case 'escape':
            e.preventDefault();
            closePlayer();
            break;
        case '0': case '1': case '2': case '3': case '4':
        case '5': case '6': case '7': case '8': case '9':
            e.preventDefault();
            if (!Number.isFinite(video.duration) || video.duration <= 0) break;
            const percent = parseInt(e.key) * 10;
            video.currentTime = Math.min((percent / 100) * video.duration, Math.max(0, video.duration - 0.1));
            showToast(`⏩ ${percent}%`);
            break;
    }
    resetInactivityTimer();
});

// Initialize on page load
document.addEventListener('DOMContentLoaded', initEpisodes);