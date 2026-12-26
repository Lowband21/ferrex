import { existsSync, globSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join, sep } from 'node:path';
import { parse } from 'parse5';

const site = 'https://docs.ferrexmedia.org';
const pages = new Map();
const errors = new Set();

// Read the built HTML so this also covers generated headings, menus and redirects.
function collect(node, page) {
  const attrs = Object.fromEntries((node.attrs ?? []).map(({ name, value }) => [name, value]));
  if (attrs.id) page.ids.add(attrs.id);
  if (node.tagName === 'a' && attrs.href) page.links.add(attrs.href);
  if (node.tagName === 'link' && attrs.rel === 'canonical' && !attrs.href?.startsWith(site + '/')) {
    errors.add(`${page.path} has an unexpected canonical URL: ${attrs.href}`);
  }
  for (const child of node.childNodes ?? []) collect(child, page);
}

for (const file of readdirSync('dist', { recursive: true })) {
  if (!file.endsWith('.html')) continue;
  const path = '/' + file.split(sep).join('/').replace(/(^|\/)index\.html$/, '$1');
  const page = { path, ids: new Set(), links: new Set() };
  collect(parse(readFileSync(join('dist', file), 'utf8')), page);
  pages.set(path, page);
}

function check(from, href) {
  const url = new URL(href, new URL(from, site));
  const path = decodeURIComponent(url.pathname);
  if (url.origin === 'https://ferrexmedia.org' && path !== '/' &&
      (pages.has(path) || pages.has(path + '/') || path === '/changelog.md')) {
    errors.add(`${from} → ${href} uses the website domain for a guide`);
    return;
  }
  if (url.origin === site) {
    const target = pages.get(path);
    if (target) {
      if (!url.hash || target.ids.has(decodeURIComponent(url.hash.slice(1)))) return;
    } else if (statSync(join('dist', path), { throwIfNoEntry: false })?.isFile()) {
      return;
    }
  } else {
    // Check links to this checkout locally. No network access is needed.
    const source = url.hostname === 'github.com' &&
      path.match(/^\/Lowband21\/ferrex\/(?:blob|tree|edit)\/main\/(.+)$/);
    if (!source || existsSync(join('..', source[1]))) return;
  }
  errors.add(`${from} → ${href}`);
}

for (const { path, links } of pages.values()) {
  for (const href of links) check(path, href);
}
// The website, app Help and package managers all link straight to guides.
// Keep these globs away from dependency trees and generated client output.
const sources = globSync([
  '*.md', 'docs/*.md', '.github/*.md', '.github/ISSUE_TEMPLATE/*.yml', '.env.example',
  'crates/*/*.md', 'crates/*/tests/*.md', 'crates/ferrex-player-ui/src/domains/settings/server_playback.rs',
  'mobile/*/*.md', 'mobile/shared/codegen/*.md', 'packaging/*/*.md', 'nix/*/*.md',
  'flatpak/*.metainfo.xml', 'unraid/*.xml', 'nix/image.nix', 'nix/modules/ferrex-server.nix',
], { cwd: '..' });
for (const file of sources) {
  const source = readFileSync(join('..', file), 'utf8');
  for (const [url] of source.matchAll(/https:\/\/(?:docs\.)?ferrexmedia\.org\/[^\s)<>\]"'`]*/g)) {
    check(file, url.replace(/[.,]+$/, ''));
  }
}

if (errors.size) {
  console.error('Broken documentation links:\n' + [...errors].sort().join('\n'));
  process.exitCode = 1;
} else {
  console.log(`Checked links in ${pages.size} HTML pages and ${sources.length} source files.`);
}
