(function (root) {
    function normalizeProgressKey(url) {
        try {
            const origin = root && root.location && root.location.origin
                ? root.location.origin
                : 'http://localhost';
            return new URL(url, origin).pathname;
        } catch (e) {
            return url;
        }
    }

    root.normalizeProgressKey = normalizeProgressKey;

    if (typeof module !== 'undefined' && module.exports) {
        module.exports = { normalizeProgressKey };
    }
})(typeof window !== 'undefined' ? window : globalThis);
