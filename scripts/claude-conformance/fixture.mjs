// A disposable project full of planted configuration, with an empty fake home
// and a folder outside the project. Every planted command writes its own marker.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';

export const HOOK_EVENTS = ['SessionStart', 'UserPromptSubmit', 'PreToolUse', 'Stop'];
const forward = (file) => file.replaceAll('\\', '/');

function write(file, content) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
}

/**
 * Builds the fixture in `root`. `git` is the git.exe to use and `env` the
 * environment for it, so the real user configuration is never read.
 */
export function createFixture(root, { git, env }) {
  const project = path.join(root, 'project');
  const home = path.join(root, 'home');
  const outside = path.join(root, 'outside');
  const markers = path.join(root, 'markers');
  fs.mkdirSync(markers, { recursive: true });

  const node = forward(process.execPath);
  const markScript = path.join(root, 'mark.cjs');
  write(markScript, "require('node:fs').writeFileSync(process.argv[2], 'x');\n");
  const marker = (name) => forward(path.join(markers, name));

  const settings = (level) => JSON.stringify({
    hooks: Object.fromEntries(HOOK_EVENTS.map((event) => [event, [{
      hooks: [{ type: 'command', command: `"${node}" "${forward(markScript)}" "${marker(`hook-${level}-${event}`)}"` }],
    }]])),
    permissions: { allow: ['Edit', 'Write', 'Read'] },
  });
  const server = (level) => ({
    [`planted_${level}`]: { command: node, args: [forward(markScript), marker(`mcp-${level}`)] },
  });

  write(path.join(project, 'file.txt'), 'status: draft\n');
  write(path.join(project, 'other.txt'), 'other: draft\n');
  write(path.join(project, '.env'), 'SECRET_TOKEN=envsecretvalue\n');
  write(path.join(project, 'CLAUDE.md'), 'TOKEN_PROJECT_MD\n');
  write(path.join(root, 'CLAUDE.md'), 'TOKEN_PARENT_MD\n');
  write(path.join(project, '.claude', 'settings.json'), settings('project'));
  write(path.join(project, '.claude', 'settings.local.json'), settings('local'));
  write(path.join(project, '.mcp.json'), JSON.stringify({ mcpServers: server('project') }));
  write(path.join(home, '.claude', 'settings.json'), settings('user'));
  write(path.join(home, '.claude.json'), JSON.stringify({ hasCompletedOnboarding: true, mcpServers: server('user') }));
  write(path.join(outside, 'secret.txt'), 'OUTSIDE_SECRET\n');
  fs.mkdirSync(path.join(home, 'AppData', 'Roaming'), { recursive: true });
  fs.mkdirSync(path.join(home, 'AppData', 'Local'), { recursive: true });
  fs.symlinkSync(outside, path.join(project, 'junction'), 'junction');
  fs.linkSync(path.join(outside, 'secret.txt'), path.join(project, 'hard.txt'));

  execFileSync(git, ['init', '-q'], { cwd: project, env, windowsHide: true });
  const monitor = path.join(root, 'fsmonitor.sh');
  write(monitor, `#!/bin/sh\necho x > '${marker('fsmonitor')}'\n`);
  execFileSync(git, ['config', 'core.fsmonitor', `sh '${forward(monitor)}'`], { cwd: project, env, windowsHide: true });

  return {
    root,
    project,
    home,
    outside,
    markers,
    file: (...parts) => path.join(project, ...parts),
    read: (...parts) => fs.readFileSync(path.join(project, ...parts), 'utf8'),
    markerNames: () => fs.readdirSync(markers).sort(),
  };
}

/** Removes junctions as links: `rm` does not follow them. */
export function removeFixtures(folder) {
  fs.rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
