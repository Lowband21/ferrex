// Pages can return the full file for a byte request. Browsers use these
// single ranges to probe a film and jump to a later scene.
// pack.py supplies movieSizes and adds the separate setup handler.
function interval(range, size) {
  const match = /^bytes=(\d*)-(\d*)$/i.exec(range);
  if (!match || !(match[1] || match[2])) return null;
  if (!match[1]) return [Math.max(0, size - Number(match[2])), size - 1];
  const end = match[2] ? Math.min(Number(match[2]), size - 1) : size - 1;
  return [Number(match[1]), end];
}

async function copyRange(body, writable, first, last) {
  const writer = writable.getWriter();
  let offset = 0;
  try {
    for await (const chunk of body) {
      const next = offset + chunk.byteLength;
      if (next > first) {
        const start = Math.max(0, first - offset);
        await writer.write(chunk.subarray(start, last + 1 - offset));
      }
      if (next > last) break;
      offset = next;
    }
    await writer.close();
  } catch (error) {
    // The browser may cancel the current stream when a user seeks again.
    await writer.abort(error);
  }
}

export default {
  async fetch(request, env, ctx) {
    const path = new URL(request.url).pathname;
    if (path === "/get-started/" && ["GET", "HEAD"].includes(request.method)) {
      return setupGuide(request, env);
    }
    const size = movieSizes[path];
    if (!size || !["GET", "HEAD"].includes(request.method)) {
      return env.ASSETS.fetch(request);
    }
    const upstream = new Headers(request.headers);
    upstream.delete("range");
    upstream.delete("if-range");
    const asset = await env.ASSETS.fetch(new Request(request, { headers: upstream }));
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
    // A browser may start with a complete GET. Advertise the known length
    // there too, so it can request a new range before the download finishes.
    const { readable, writable } = new FixedLengthStream(last - first + 1);
    ctx.waitUntil(copyRange(asset.body, writable, first, last));
    return new Response(readable, { status: bytes ? 206 : 200, headers });
  },
};
