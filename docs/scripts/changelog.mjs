import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

const checkpoint = /<!-- ferrex-history: ([0-9a-f]{40}) -->/;
const version = /^\d+\.\d+\.\d+(?:-[\w.-]+)?$/;

// A build may have the product's version refs, an exported release index, or
// just the public Git history. Never guess a version from Cargo or a subject.
function labels(git, index) {
  const result = new Map();
  const refs = git('for-each-ref', '--format=%(objectname) %(refname:lstrip=3)', 'refs/ferrex-dev/versions/');
  for (const line of refs.trim().split('\n')) {
    const [commit, name] = line.split(' ');
    if (version.test(name)) result.set(commit, name);
  }
  if (index) {
    const data = JSON.parse(readFileSync(index, 'utf8'));
    for (const entry of data.releases ?? data) {
      if (entry.on_main === false) continue;
      const { commit, version: name } = entry;
      if (!/^[0-9a-f]{40}$/.test(commit) || !version.test(name)) {
        throw new Error('Invalid commit or version in the release index');
      }
      if (result.has(commit) && result.get(commit) !== name) {
        throw new Error('Conflicting release versions for ' + commit);
      }
      result.set(commit, name);
    }
  }
  return result;
}

// Produce a static download without rewriting the checkout, creating another
// release, or passing Git history to a package build.
export function changelog(root = resolve('..'), index = process.env.FERREX_DOCS_RELEASES) {
  const archive = readFileSync(join(root, 'CHANGELOG.md'), 'utf8');
  const base = archive.match(checkpoint)?.[1];
  const start = archive.indexOf('\n## ');
  if (!base || start < 0) throw new Error('Missing history checkpoint or entries in CHANGELOG.md');
  if (!existsSync(join(root, '.git'))) return archive;

  const git = (...args) => execFileSync('git', args, {
    cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
    maxBuffer: 16 * 1024 * 1024,
  });
  let since = base;
  try {
    git('merge-base', '--is-ancestor', base, 'HEAD');
  } catch (error) {
    if (error.status !== 1 && error.status !== 128) throw error;
    // A public import may have new commit IDs. In a complete clone we can
    // still find where the saved checkpoint first appeared on this branch.
    const shallow = git('rev-parse', '--is-shallow-repository').trim() === 'true';
    since = shallow ? '' : git('log', '--first-parent', '-1', '--format=%H',
      '-S' + base, '--', 'CHANGELOG.md').trim();
    if (!since) {
      console.warn('Changelog checkpoint unavailable. Using the archive. Fetch full history to include newer changes.');
      return archive;
    }
  }

  const log = git('log', '--first-parent', '-z', '--format=%H%x00%cs%x00%s',
    since + '..HEAD', '--', '.', ':(exclude)goals/**', ':(exclude)CHANGELOG.md');
  if (!log) return archive;
  const versions = labels(git, index);
  const rows = log.slice(0, -1).split('\0');
  const additions = [];
  let day;
  for (let i = 0; i < rows.length; i += 3) {
    const [commit, date, subject] = rows.slice(i, i + 3);
    if (!subject || /^[a-z]+\((agents|goals?|scratch)\)!?:/.test(subject)) continue;
    if (day !== date) {
      if (day) additions.push('');
      additions.push('## ' + date, '');
      day = date;
    }
    const label = versions.get(commit) ?? commit.slice(0, 12);
    const breaking = /^[a-z]+(\([^)]*\))?!:/.test(subject) ? ' ⚠' : '';
    const text = subject.replace(/[<>\[\]\\]/g, '\\$&');
    additions.push('- **' + label + '**' + breaking + ' ' + text);
  }
  if (!additions.length) return archive;
  const header = archive.slice(0, start).replace(base, rows[0]);
  const older = archive.slice(start + 1);
  const sameDay = '## ' + day + '\n\n';
  const rest = older.startsWith(sameDay) ? older.slice(sameDay.length) : '\n' + older;
  return header + '\n' + additions.join('\n') + '\n' + rest;
}
