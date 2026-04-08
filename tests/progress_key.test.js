const assert = require('node:assert/strict');
const { normalizeProgressKey } = require('../assets/progress_key.js');

assert.equal(normalizeProgressKey('/Bleach/Episode_01.mkv'), '/Bleach/Episode_01.mkv');
assert.equal(
    normalizeProgressKey('http://192.168.1.20:8080/Bleach/Episode_02.mkv?token=abc#part'),
    '/Bleach/Episode_02.mkv'
);
assert.equal(
    normalizeProgressKey('Bleach/Episode_03.mkv'),
    '/Bleach/Episode_03.mkv'
);
assert.equal(normalizeProgressKey('not a valid url\n\u0000'), '/not%20a%20valid%20url');
assert.equal(normalizeProgressKey('http://[:::1'), 'http://[:::1');

console.log('progress_key normalization tests passed');
