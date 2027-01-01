// Enrich the Dioxus setup guide without sending the visitor's browser to an API.
// Keep the static guides when there are no suitable builds or GitHub is slow.
const repo = "Lowband21/ferrex";
const releases = "https://github.com/" + repo + "/releases";

function chooseBuilds(rows) {
  let weekly, nightly;
  for (const row of rows) {
    const tag = row.tag_name;
    const published = Date.parse(row.published_at);
    if (row.draft !== false || !Number.isFinite(published) || !Array.isArray(row.assets)) continue;
    const daily = tag === "nightly" && row.prerelease === true;
    if (!daily && !(row.prerelease === false && /^v\d+\.\d+\.\d+$/.test(tag))) continue;
    // Construct destinations from the fixed repository, tag and site allowlist.
    // Never copy HTML, repository names or arbitrary URLs from the API.
    const path = releases + "/download/" + tag + "/";
    const files = new Set(row.assets
      .filter(a => a.state === "uploaded" && a.size > 0 && a.browser_download_url === path + a.name)
      .map(a => a.name));
    // An interrupted publication must not offer an orphaned TV list or IPK.
    const tv = ["ferrex-webos.json", "ferrex-player-webos-arm.ipk", "ferrex-webos-media.tar.gz"];
    if (!tv.every(name => files.has(name))) tv.forEach(name => files.delete(name));
    if (!files.has("SHA256SUMS") || !playerFiles.some(name => files.has(name))) continue;
    const build = { tag, path, files, published };
    if (daily) nightly = build;
    else if (!weekly || build.published > weekly.published) weekly = build;
  }
  return { selected: weekly || nightly, alternative: Boolean(weekly && nightly) };
}

async function publishedBuilds() {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 1500);
  const read = async name => {
    const result = await fetch("https://api.github.com/repos/" + repo + "/releases/" + name, {
      headers: { "User-Agent": "ferrexmedia.org", Accept: "application/vnd.github+json" },
      // Older Workers runtimes only accept manual or follow. A redirect
      // leaves the static guides in place without contacting a second host.
      redirect: "manual",
      signal: controller.signal,
      cf: { cacheEverything: true, cacheTtlByStatus: { "200-299": 300, "400-403": 60, "404": 300, "405-599": 60 } },
    });
    if (result.ok) return [await result.json()];
    if (result.status === 404) return [];
    // Without an answer about one, the other could be offered in its place.
    throw new Error("No answer from GitHub");
  };
  try {
    // Every nightly stays in the list of releases, and a weekly one can be far
    // down in it. Ask for the two by name.
    return chooseBuilds((await Promise.all([read("latest"), read("tags/nightly")])).flat());
  } catch {
    // The links in the static export still work.
  } finally {
    clearTimeout(timer);
  }
  return {};
}

async function setupGuide(request, env) {
  // An asset validator would cover the guide, but not its changing downloads.
  const upstream = new Headers(request.headers);
  upstream.delete("if-none-match");
  upstream.delete("if-modified-since");
  const response = await env.ASSETS.fetch(new Request(request, { headers: upstream }));
  if (response.status !== 200) return response;
  const page = new Response(response.body, response);
  for (const key of ["content-length", "etag", "last-modified"]) page.headers.delete(key);
  page.headers.set("Cache-Control", "no-store");
  if (request.method === "HEAD") return page;

  // Stream the introduction and setup steps while looking up the releases.
  const lookup = publishedBuilds();
  return new HTMLRewriter().on("[data-release], [data-package]", {
    async element(node) {
      const { selected, alternative } = await lookup;
      if (!selected) return;
      const file = node.getAttribute("data-package");
      const role = node.getAttribute("data-release");
      const daily = selected.tag === "nightly";
      if (file && selected.files.has(file)) {
        node.setAttribute("href", selected.path + file);
        node.removeAttribute("hidden");
      } else if (role === "fallback") node.remove();
      else if (role === "offered") node.removeAttribute("hidden");
      else if (role === "edition") {
        node.setInnerContent(daily ? "Nightly prerelease" : "Weekly release " + selected.tag);
      } else if (role === "description") {
        const date = new Date(selected.published).toLocaleDateString("en-GB", {
          day: "numeric", month: "short", year: "numeric", timeZone: "UTC",
        });
        node.setInnerContent(daily
          ? "Published " + date + ". Player versions can vary. Earlier nightlies stay on GitHub."
          : "These files stay available when the next release arrives. Player versions can vary.");
      } else if (role === "notes") {
        node.setAttribute("href", releases + "/tag/" + selected.tag);
      } else if (role === "nightly" && alternative) {
        node.setAttribute("href", releases + "/tag/nightly");
        node.removeAttribute("hidden");
      }
    },
  }).transform(page);
}
