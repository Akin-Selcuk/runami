// Opens episodes in mpv on this PC. The "Browser" button still uses the player on the page.
(() => {
    const list = document.querySelector('.plays-in-mpv');
    const status = document.getElementById('mpv-status');
    let starting = false;
    let hideTimer;

    function showStatus(text, episode) {
        clearTimeout(hideTimer);
        status.textContent = text;
        status.classList.add('visible');
        if (episode) {
            const button = document.createElement('button');
            button.className = 'browser-btn';
            button.textContent = 'Play in browser';
            button.addEventListener('click', () => {
                status.classList.remove('visible');
                playVideo(episode.dataset.url);
            });
            status.append(button);
        } else {
            hideTimer = setTimeout(() => status.classList.remove('visible'), 4000);
        }
    }

    async function openInMpv(episode) {
        // Ignores the second click of a double click
        if (starting) return;
        starting = true;
        showStatus('Opening in mpv...');
        try {
            const response = await fetch('/mpv/play', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    device: list.dataset.device,
                    anime: list.dataset.anime,
                    episode: episode.dataset.episode
                })
            });
            if (response.ok) {
                showStatus('Playing in mpv');
            } else {
                const { error } = await response.json();
                showStatus(error, episode);
            }
        } catch (e) {
            showStatus('Runami is not running anymore.');
        } finally {
            starting = false;
        }
    }

    // Runs before the click handlers in player.js
    list.addEventListener('click', (e) => {
        const episode = e.target.closest('.episode-link');
        if (!episode || e.target.closest('.browser-btn')) return;
        e.stopPropagation();
        openInMpv(episode);
    }, true);
})();
