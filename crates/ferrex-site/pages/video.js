// Pages can return the full file for a byte request. Browsers use these
// single ranges to probe a film and jump to a later scene.
// pack.py supplies the movie lengths and digests and adds the separate setup handler.
function interval(range, size) {
  const match = /^bytes=(\d*)-(\d*)$/i.exec(range);
  if (!match || !(match[1] || match[2])) return null;
  if (!match[1]) return [Math.max(0, size - Number(match[2])), size - 1];
  const end = match[2] ? Math.min(Number(match[2]), size - 1) : size - 1;
  return [Number(match[1]), end];
}

// Keep the bytes in the runtime's native streams. Iterating over network
// chunks in JavaScript can exhaust a Pages Function's CPU budget mid-film.
function exactLength(body, length, ctx) {
  const { readable, writable } = new FixedLengthStream(length);
  // A seek or a closed player cancels the previous response.
  ctx.waitUntil(body.pipeTo(writable).catch(() => {}));
  return readable;
}

async function seek(request, env, ctx, asset, movie, first, last) {
  const { size, digest } = movie;
  const span = `bytes ${first}-${last}/${size}`;
  // Pages may ignore Range. The Cache API can slice a complete response
  // with a known length. A content key keeps previous deployments isolated.
  const key = new URL(`/films/${digest}`, request.url).href;
  const query = new Request(key, { headers: { Range: `bytes=${first}-${last}` } });
  try {
    const cache = await caches.open("ferrex-films");
    let hit = await cache.match(query);
    if (!hit) {
      const body = exactLength(asset.body, size, ctx);
      await cache.put(key, new Response(body, {
        headers: { "Cache-Control": "public, max-age=86400" },
      }));
      hit = await cache.match(query);
    }
    if (hit?.status === 206 && hit.headers.get("content-range") === span) {
      if (!asset.bodyUsed && !asset.body.locked) await asset.body.cancel();
      return hit.body;
    }
    await hit?.body?.cancel();
  } catch {
    // A cache can be unavailable or decline the insert.
  }

  // Keep seeking available without a cache. Each build enforces the
  // 25 MiB per-file limit. Read at most one asset for this fallback.
  if (asset.bodyUsed || asset.body.locked) asset = await env.ASSETS.fetch(request);
  if (asset.status !== 200) throw new Error("Film unavailable");
  return new Uint8Array(await asset.arrayBuffer(), first, last - first + 1);
}

export default {
  async fetch(request, env, ctx) {
    const path = new URL(request.url).pathname;
    if (path === "/get-started/" && ["GET", "HEAD"].includes(request.method)) {
      return setupGuide(request, env);
    }
    const movie = movies[path];
    if (!movie || !["GET", "HEAD"].includes(request.method)) {
      return env.ASSETS.fetch(request);
    }
    const { size } = movie;
    const upstream = new Headers(request.headers);
    upstream.delete("range");
    upstream.delete("if-range");
    const original = new Request(request, { headers: upstream });
    const asset = await env.ASSETS.fetch(original);
    if (asset.status !== 200) return asset;

    const headers = new Headers(asset.headers);
    headers.set("Accept-Ranges", "bytes");
    const validator = request.headers.get("if-range");
    const valid = !validator || validator === headers.get("etag") ||
      validator === headers.get("last-modified");
    if (request.method === "HEAD") return new Response(null, { headers });
    const bytes = valid && interval(request.headers.get("range") || "", size);
    const [first, last] = bytes || [0, size - 1];
    headers.delete("content-length");
    if (first > last) {
      await asset.body.cancel();
      headers.set("Content-Range", `bytes */${size}`);
      return new Response(null, { status: 416, headers });
    }
    if (bytes) headers.set("Content-Range", `bytes ${first}-${last}/${size}`);
    const body = first === 0 && last === size - 1
      ? exactLength(asset.body, size, ctx)
      : await seek(original, env, ctx, asset, movie, first, last);
    return new Response(body, { status: bytes ? 206 : 200, headers });
  },
};
