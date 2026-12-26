import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { changelog } from './changelog.mjs';

test('serve a checkpoint without Git, then extend it from history without touching package inputs', t => {
  const root = mkdtempSync(join(tmpdir(), 'ferrex-changelog-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, 'CHANGELOG.md');
  const archive = (hash) => '# Changelog\n\n<!-- ferrex-history: ' + hash +
    ' -->\n\n## 2026-01-02\n\n- **1.0.0** first\n';
  writeFileSync(file, archive('a'.repeat(40)));
  assert.equal(changelog(root, ''), archive('a'.repeat(40)));

  const git = (...args) => execFileSync('git', args, {
    cwd: root, encoding: 'utf8',
    env: {
      PATH: process.env.PATH, HOME: root, GIT_CONFIG_NOSYSTEM: '1',
      GIT_AUTHOR_DATE: '2026-01-02T12:00:00Z', GIT_COMMITTER_DATE: '2026-01-02T12:00:00Z',
    },
  }).trim();
  git('init', '-q', '-b', 'main');
  git('config', 'user.name', 'Test');
  git('config', 'user.email', 'test@example.org');
  function commit(name, body, subject) {
    writeFileSync(join(root, name), body);
    git('add', name);
    git('commit', '-qm', subject);
    return git('rev-parse', 'HEAD');
  }
  const base = commit('src', 'one', 'feat: first');
  commit('CHANGELOG.md', archive(base), 'docs: archive');
  assert.equal(changelog(root, ''), archive(base));

  const second = commit('src', 'two', 'feat: second');
  git('update-ref', 'refs/ferrex-dev/versions/1.1.0', second);
  commit('other', 'unused', 'docs(goals): internal');
  mkdirSync(join(root, 'goals'));
  commit('goals/history.md', 'unused', 'docs: internal');
  const third = commit('src', 'three', 'fix(player)!: third <title>');
  const generated = changelog(root, '');
  assert.ok(generated.includes('**' + third.slice(0, 12) + '** ⚠ fix(player)!: third \\<title\\>'));
  assert.match(generated, /- \*\*1\.1\.0\*\* feat: second\n- \*\*1\.0\.0\*\* first/);
  assert.equal(generated.match(/## 2026-01-02/g).length, 1);
  assert.doesNotMatch(generated, /internal|docs: archive/);
  assert.equal(generated, changelog(root, ''));
  assert.equal(readFileSync(file, 'utf8'), archive(base));
  assert.equal(git('status', '--porcelain'), '');

  const index = join(root, 'releases.json');
  writeFileSync(index, JSON.stringify({ releases: [{ version: '2.0.0', commit: third }] }));
  assert.match(changelog(root, index), /\*\*2\.0\.0\*\* ⚠ fix/);
  writeFileSync(index, JSON.stringify([{ version: '3.0.0', commit: second }]));
  assert.throws(() => changelog(root, index), /Conflicting release versions/);

  // In a rewritten public history the archive may point to an unknown hash.
  const imported = archive('f'.repeat(40));
  commit('CHANGELOG.md', imported, 'docs: import history');
  const update = commit('src', 'four', 'fix: fourth');
  const afterImport = changelog(root, '');
  assert.match(afterImport, /fix: fourth/);
  assert.doesNotMatch(afterImport, /second|third|internal|import history/);
  assert.ok(afterImport.includes('ferrex-history: ' + update));

  const shallow = join(root, 'shallow');
  git('clone', '-q', '--depth=1', '--no-local', root, shallow);
  assert.equal(changelog(shallow, ''), imported);
  assert.equal(readFileSync(file, 'utf8'), imported);
});
