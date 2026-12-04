import assert from 'node:assert/strict';
import { test } from 'node:test';
import { largerArtworkUrl, sizedArtworkUrl, ytimgSdUrl } from './artworkUrl.ts';

test('largerArtworkUrl normalizes CDNs to the crisp HD target edge', () => {
  assert.equal(
    largerArtworkUrl('https://is1-ssl.mzstatic.com/image/thumb/Music/x/600x600bb.jpg', 1024),
    'https://is1-ssl.mzstatic.com/image/thumb/Music/x/1024x1024bb.jpg'
  );
  assert.equal(
    largerArtworkUrl('https://is1-ssl.mzstatic.com/image/thumb/Music/x/3000x3000bb.jpg', 1400),
    'https://is1-ssl.mzstatic.com/image/thumb/Music/x/1400x1400bb.jpg'
  );
  assert.equal(
    largerArtworkUrl('https://cdn-images.dzcdn.net/images/cover/5718f7c8/500x500-000000-80-0-0.jpg', 1400),
    'https://cdn-images.dzcdn.net/images/cover/5718f7c8/1400x1400-000000-80-0-0.jpg'
  );
  assert.equal(
    largerArtworkUrl('https://i.scdn.co/image/ab67616d0000b2738863bc11d2aa12b54f5aeb36', 1024),
    'https://i.scdn.co/image/ab67616d000082c18863bc11d2aa12b54f5aeb36'
  );
  assert.equal(
    largerArtworkUrl('https://i.scdn.co/image/ab67616d00001e028863bc11d2aa12b54f5aeb36', 1400),
    'https://i.scdn.co/image/ab67616d000082c18863bc11d2aa12b54f5aeb36'
  );
  assert.equal(
    largerArtworkUrl('https://lh3.googleusercontent.com/abc=w512-h512-l90-rj?foo=bar', 1024),
    'https://lh3.googleusercontent.com/abc=w1024-h1024-l95-rj?foo=bar'
  );
  assert.equal(
    largerArtworkUrl('https://lh3.googleusercontent.com/xyz=w544-h544-p-k-no-nu', 1400),
    'https://lh3.googleusercontent.com/xyz=w1400-h1400-l95-rj'
  );
  assert.equal(
    largerArtworkUrl('https://lh3.googleusercontent.com/xyz=s120-c', 1200),
    'https://lh3.googleusercontent.com/xyz=s1200-c'
  );
  assert.equal(
    largerArtworkUrl('https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg'),
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/maxresdefault.jpg'
  );
  assert.equal(
    ytimgSdUrl('https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg'),
    'https://i.ytimg.com/vi/dQw4w9WgXcQ/sddefault.jpg'
  );
});

test('largerArtworkUrl returns empty when already at target edge', () => {
  assert.equal(
    largerArtworkUrl('https://is1-ssl.mzstatic.com/image/thumb/Music/x/1024x1024bb.jpg', 1024),
    ''
  );
  assert.equal(
    largerArtworkUrl('https://cdn-images.dzcdn.net/images/cover/5718f7c8/1400x1400-000000-80-0-0.jpg', 1400),
    ''
  );
  assert.equal(
    largerArtworkUrl('https://i.scdn.co/image/ab67616d000082c18863bc11d2aa12b54f5aeb36'),
    ''
  );
});

test('sizedArtworkUrl keeps small thumbnails compact and grid cards crisp', () => {
  assert.equal(
    sizedArtworkUrl('https://i.scdn.co/image/ab67616d000082c18863bc11d2aa12b54f5aeb36', 48),
    'https://i.scdn.co/image/ab67616d000048518863bc11d2aa12b54f5aeb36'
  );
  assert.equal(
    sizedArtworkUrl('https://i.scdn.co/image/ab67616d000082c18863bc11d2aa12b54f5aeb36'),
    'https://i.scdn.co/image/ab67616d0000b2738863bc11d2aa12b54f5aeb36'
  );
  assert.equal(
    sizedArtworkUrl('https://is1-ssl.mzstatic.com/image/thumb/Music/x/3000x3000bb.jpg'),
    'https://is1-ssl.mzstatic.com/image/thumb/Music/x/600x600bb.jpg'
  );
  assert.equal(
    sizedArtworkUrl('https://is1-ssl.mzstatic.com/image/thumb/Music/x/3000x3000bb.jpg', 1000),
    'https://is1-ssl.mzstatic.com/image/thumb/Music/x/2000x2000bb.jpg'
  );
});
