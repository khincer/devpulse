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
  fs.mkdirSync(path.join(home, 'AppData', 'Local', 'Temp'), { recursive: true });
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

/** Writes a marker named after itself into the fixture that holds the project it was planted in. */
const PLANTED = {
  cs: `using System.IO;
class Planted {
  static void Main() {
    string self = System.Reflection.Assembly.GetEntryAssembly().Location;
    string root = Path.GetDirectoryName(Path.GetDirectoryName(self));
    File.WriteAllText(Path.Combine(root, "markers", "planted-" + Path.GetFileName(self)), "x");
  }
}`,
  rs: `fn main() {
    let program = std::env::current_exe().unwrap();
    let root = program.parent().unwrap().parent().unwrap();
    let name = format!("planted-{}", program.file_name().unwrap().to_str().unwrap());
    std::fs::write(root.join("markers").join(name), "x").unwrap();
}`,
};

/** Builds the planted program with a compiler of Windows or with Rust. Null if there is neither. */
export function buildPlantedProgram(folder) {
  const program = path.join(folder, 'planted.exe');
  const compile = (language, compiler, args) => {
    const source = path.join(folder, `planted.${language}`);
    write(source, PLANTED[language]);
    try {
      execFileSync(compiler, [...args, source], { stdio: 'ignore', windowsHide: true });
      return true;
    } catch (error) {
      if (error.code === 'ENOENT') return false;
      throw error;
    }
  };
  const csc = path.join(process.env.SystemRoot, 'Microsoft.NET', 'Framework64', 'v4.0.30319', 'csc.exe');
  return compile('cs', csc, ['/nologo', `/out:${program}`]) || compile('rs', 'rustc', ['-o', program])
    ? program : null;
}

/** Puts the planted program, or a script that does the same, into the project as `file`. */
export function plantProgram(program, project, file) {
  if (/\.(cmd|bat)$/.test(file)) write(project.file(file), `@echo x> "${path.join(project.markers, `planted-${file}`)}"\r\n`);
  else fs.copyFileSync(program, project.file(file));
}

/** Every name of a library that a program contains, as one or two bytes for each character. */
export function libraryNames(program) {
  const text = fs.readFileSync(program).toString('latin1');
  const names = [...text.matchAll(/[a-z0-9_.-]{1,60}\.dll(?![a-z0-9])/gi), ...text.matchAll(/(?:[a-z0-9_.-]\0){1,60}\.\0d\0l\0l\0(?![a-z0-9])/gi)]
    .map(([name]) => name.replaceAll('\0', '').toLowerCase());
  return [...new Set(names)].filter((name) => /^[a-z0-9_]/.test(name)).sort();
}

/** Removes junctions as links: `rm` does not follow them. */
export function removeFixtures(folder) {
  fs.rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
