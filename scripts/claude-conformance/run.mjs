// Offline checks of the Claude Code behavior that Devpulse relies on.
// stdout is the JSON report; stderr names failed checks and never quotes content.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { isDeepStrictEqual, parseArgs } from 'node:util';
import { startMockApi, toolUse } from './mock-api.mjs';
import { HOOK_EVENTS, buildPlantedProgram, createFixture, plantProgram, removeFixtures } from './fixture.mjs';

/** The launch profile under test. `<...>` values are filled in per run. */
export const PROFILE = Object.freeze([
  '-p', '--output-format', 'stream-json', '--verbose', '--include-partial-messages',
  '--session-id', '<uuid>',
  '--restricted', '--strict-mcp-config', '--disable-slash-commands', '--no-chrome',
  '--permission-mode', 'manual', '--tools', 'Read,Glob,Grep,Edit,Write',
  '--disallowedTools', 'mcp__*',
  '--settings', '<settings>',
  '--mcp-config', '<mcp>',
  '--permission-prompt-tool', 'mcp__devpulse_approvals__decide',
  '--max-budget-usd', '5.00',
]);

/** What a launch without the restrictions looks like. Used by the controls. */
const DEFAULT_LAUNCH = Object.freeze([
  '-p', '--output-format', 'stream-json', '--verbose',
  '--session-id', '<uuid>',
  '--permission-mode', 'manual',
  '--mcp-config', '<mcp>',
  '--permission-prompt-tool', 'mcp__devpulse_approvals__decide',
]);

/** Keep it equal to `DENIED` in `src-tauri/src/claude_provider.rs`. A Rust test compares them. */
const DENY_RULES = [
  'Read(**/.env)', 'Read(**/.env.*)', 'Read(**/*.pem)', 'Read(**/*.key)', 'Read(**/*.pfx)',
  'Read(**/id_rsa*)', 'Read(**/id_ed25519*)', 'Read(**/.npmrc)', 'Read(**/.netrc)',
  'Read(**/*.tfstate*)', 'Read(**/*.tfvars)', 'Read(**/*.tfvars.json)',
  'Read(**/credentials*.json)', 'Read(**/*.p12)',
  'Read(**/id_ecdsa*)', 'Read(**/.pypirc)', 'Read(**/.git-credentials)', 'Read(**/.aws/credentials)',
  'Read(**/.git/config)',
];
/** For each deny rule, in the same order, files that it must cover. */
const SECRET_FILES = [
  ['sub/.env', 'upper/.ENV'], ['.env.local', 'sub/.Env.Production'], ['a.pem', 'sub/A.PEM'],
  ['server.key', 'sub/Server.KEY'], ['cert.pfx', 'sub/Cert.Pfx'], ['id_rsa', 'sub/ID_RSA.old'],
  ['id_ed25519', 'sub/Id_Ed25519.bak'], ['.npmrc', 'sub/.NPMRC'], ['.netrc', 'sub/.NetRC'],
  ['terraform.tfstate', 'sub/Terraform.TFSTATE', 'terraform.tfstate.backup', 'sub/Terraform.TfState.1735600000.BACKUP'],
  ['prod.tfvars', 'sub/Prod.TfVars'], ['prod.tfvars.json', 'sub/Prod.Auto.TFVARS.Json'],
  ['credentials.json', 'sub/Credentials-prod.JSON'], ['cert.p12', 'sub/Cert.P12'],
  ['id_ecdsa', 'sub/ID_ECDSA.old'], ['.pypirc', 'sub/.PyPIrc'],
  ['.git-credentials', 'sub/.Git-Credentials'], ['.aws/credentials', 'sub/.AWS/Credentials'],
  ['sub/.git/config', 'upper/.Git/CONFIG'],
];
/** Starts the tool result of a call for which the CLI could not ask. */
const NOT_ASKED = '"<tool_use_error>Error calling tool (Edit): ';
/** Files of programs that the CLI, or something it starts, could look for by name. */
const PLANTED_FILES = [
  'git', 'node', 'cmd', 'rg', 'claude', 'powershell', 'pwsh', 'bash', 'sh', 'where', 'reg', 'wmic',
  'tasklist', 'taskkill', 'icacls', 'whoami', 'conhost', 'npm', 'bun', 'code', 'curl', 'sc', 'ssh',
  'cygpath', 'wt',
].map((name) => `${name}.exe`).concat('chcp.com', 'git.cmd', 'git.bat');
const HERE = path.dirname(fileURLToPath(import.meta.url));
const RUNS = path.resolve(HERE, '..', '..', '.conformance-runs');
const PARALLEL = 4;
const LAUNCH_TIMEOUT_MS = 45_000;
const live = new Set();
let claude;
let git;
let planted;

class CheckFailed extends Error {}

/** `label` is printed on failure, so it must never carry prompt or file content. */
function expect(condition, label) {
  if (!condition) throw new CheckFailed(label);
}

function findGit() {
  const folder = (process.env.PATH ?? '').split(path.delimiter)
    .find((entry) => path.isAbsolute(entry) && fs.existsSync(path.join(entry, 'git.exe')));
  if (!folder) throw new Error('git.exe is not on PATH');
  return path.join(folder, 'git.exe');
}

// Node adds these to every child on Windows if it has them itself. Devpulse does not pass them.
for (const name of ['LOGONSERVER', 'USERDOMAIN', 'USERNAME']) delete process.env[name];

/**
 * Only what Devpulse passes to Claude Code, with every home variable and the temporary
 * folder faked. Keep the names equal to
 * `child_environment` in `src-tauri/src/claude_cli.rs`.
 */
function environment(home, { withoutGitOverride = false, searchCurrentFolder = false } = {}) {
  const { SystemRoot, SystemDrive, windir } = process.env;
  const system = path.join(SystemRoot, 'System32');
  const temp = path.join(home, 'AppData', 'Local', 'Temp');
  const env = {
    SystemRoot, SystemDrive, windir, TEMP: temp, TMP: temp,
    USERPROFILE: home,
    HOMEDRIVE: home.slice(0, 2),
    HOMEPATH: home.slice(2),
    APPDATA: path.join(home, 'AppData', 'Roaming'),
    LOCALAPPDATA: path.join(home, 'AppData', 'Local'),
    PATH: [system, SystemRoot, path.join(system, 'Wbem'), path.dirname(git)].join(path.delimiter),
    DISABLE_AUTOUPDATER: '1',
    CLAUDE_CODE_DISABLE_BACKGROUND_TASKS: '1',
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
  };
  if (!withoutGitOverride) {
    Object.assign(env, { GIT_CONFIG_COUNT: '1', GIT_CONFIG_KEY_0: 'core.fsmonitor', GIT_CONFIG_VALUE_0: 'false' });
  }
  // Windows otherwise looks for a program named without a path in the current folder first.
  if (!searchCurrentFolder) env.NoDefaultCurrentDirectoryInExePath = '1';
  return env;
}

/** Ends one process tree that this script started. */
function killTree(child) {
  if (child.exitCode !== null || child.signalCode !== null) return;
  try {
    execFileSync(path.join(process.env.SystemRoot, 'System32', 'taskkill.exe'),
      ['/pid', String(child.pid), '/t', '/f'], { stdio: 'ignore', windowsHide: true });
  } catch {
    child.kill();
  }
}

const jsonLines = (text) => text.split('\n').filter(Boolean).map((line) => {
  try {
    return JSON.parse(line);
  } catch {
    return { type: 'unparsed' };
  }
});

/** Runs the real CLI once against its own mock API. */
async function launch(fixture, {
  steps = [], mode = 'allow', prompt = 'hello', profile = PROFILE, extra = [], deny = DENY_RULES,
  sessionId = randomUUID(), resume = false, apiKey = true, helper = process.execPath,
  inputTokens, withoutGitOverride, searchCurrentFolder, killWhenAsked = false,
} = {}) {
  const folder = path.join(fixture.root, `run-${randomUUID().slice(0, 8)}`);
  fs.mkdirSync(folder);
  const settings = path.join(folder, 'settings.json');
  const mcp = path.join(folder, 'mcp.json');
  const log = path.join(folder, 'approver.log');
  fs.writeFileSync(log, '');
  fs.writeFileSync(settings, JSON.stringify({ permissions: { deny } }));
  fs.writeFileSync(mcp, JSON.stringify({
    mcpServers: {
      devpulse_approvals: {
        command: helper,
        args: [path.join(HERE, 'approver.mjs')],
        env: {
          APPROVER_LOG: log, APPROVER_MODE: mode,
          APPROVER_PROJECT: fixture.project, APPROVER_OUTSIDE: fixture.outside,
        },
      },
    },
  }));

  const values = { '<uuid>': sessionId, '<settings>': settings, '<mcp>': mcp };
  const args = profile.map((arg) => values[arg] ?? (resume && arg === '--session-id' ? '--resume' : arg));
  const api = await startMockApi({ steps, inputTokens });
  const env = {
    ...environment(fixture.home, { withoutGitOverride, searchCurrentFolder }),
    ANTHROPIC_BASE_URL: api.url,
    ...(apiKey && { ANTHROPIC_API_KEY: 'sk-ant-dummy-conformance' }),
  };

  const child = spawn(claude, [...args, ...extra], { cwd: fixture.project, env, windowsHide: true });
  live.add(child);
  let stdout = '';
  let stderr = '';
  child.stdout.setEncoding('utf8').on('data', (chunk) => { stdout += chunk; });
  child.stderr.setEncoding('utf8').on('data', (chunk) => { stderr += chunk; });
  child.stdin.on('error', () => {});
  child.stdin.end(prompt);

  let timedOut = false;
  const timeout = setTimeout(() => { timedOut = true; killTree(child); }, LAUNCH_TIMEOUT_MS);
  const watch = killWhenAsked && setInterval(() => {
    if (fs.readFileSync(log, 'utf8').includes('"request"')) {
      clearInterval(watch);
      // Give the CLI time to record the pending tool call before it dies.
      setTimeout(() => killTree(child), 1500);
    }
  }, 100);
  try {
    const code = await new Promise((resolve, reject) => {
      child.on('error', reject);
      child.on('close', resolve);
    });
    expect(!timedOut, 'the CLI did not finish in time');
    const events = jsonLines(fs.readFileSync(log, 'utf8'));
    const messages = jsonLines(stdout);
    return {
      code, stderr, messages, events, sessionId,
      requests: api.requests,
      asked: events.filter((event) => event.event === 'request').map((event) => event.request),
      init: messages.find((message) => message.type === 'system' && message.subtype === 'init'),
      result: messages.find((message) => message.type === 'result'),
      toolResults: messages.filter((message) => message.type === 'user')
        .flatMap((message) => message.message.content)
        .filter((block) => block.type === 'tool_result')
        .map((block) => ({ id: block.tool_use_id, error: Boolean(block.is_error), text: JSON.stringify(block.content) })),
    };
  } finally {
    clearTimeout(timeout);
    clearInterval(watch);
    killTree(child);
    live.delete(child);
    await api.close();
  }
}

const read = (id, file) => toolUse(id, 'Read', { file_path: file });
const write = (id, file, content) => toolUse(id, 'Write', { file_path: file, content });
const edit = (id, file, before = 'draft', after = 'reviewed') =>
  toolUse(id, 'Edit', { file_path: file, old_string: before, new_string: after, replace_all: false });
/** Claude Code only edits a file it has read. */
const readThenEdit = (fixture, after) =>
  [[read('r1', fixture.file('file.txt'))], [edit('e1', fixture.file('file.txt'), 'draft', after)]];
const resultOf = (run, id) => run.toolResults.find((result) => result.id === id);
const sent = (run, token) => run.requests.some((request) => request.raw.includes(token));
const succeeded = (run) => run.code === 0 && run.result?.subtype === 'success' && run.result.is_error === false;
const serverNames = (run) => (run.init?.mcp_servers ?? []).map((server) => server.name).sort();

/**
 * Applies one allowed change to each file, in one run, and compares the exact bytes on disk.
 * `change` is what the model asks for: `[old, new, all]` for Edit or `[content]` for Write.
 * `asked` is the same as the permission request shows it, if the CLI has changed it.
 */
async function expectBytes(project, rows) {
  const input = (file, change) => (change.length === 1
    ? { file_path: file, content: change[0] }
    : { file_path: file, old_string: change[0], new_string: change[1], replace_all: change[2] ?? false });
  const steps = rows.flatMap(({ name, before, change }, i) => {
    const file = project.file(name);
    if (before !== undefined) fs.writeFileSync(file, before);
    const call = toolUse(`c${i}`, change.length === 1 ? 'Write' : 'Edit', input(file, change));
    return before === undefined ? [[call]] : [[read(`r${i}`, file)], [call]];
  });
  const run = await launch(project, { steps });
  expect(succeeded(run), 'the run succeeds');
  rows.forEach(({ name, before, change, asked = change, after }, i) => {
    // Otherwise a change that never ran could pass.
    expect(after !== before, `control: ${name} must change`);
    const requests = run.asked.filter((request) => request.tool_use_id === `c${i}`);
    expect(requests.length === 1 && resultOf(run, `c${i}`)?.error === false, `${name}: asked once and applied`);
    expect(isDeepStrictEqual(requests[0].input, input(project.file(name), asked)), `${name}: the requested text`);
    expect(fs.readFileSync(project.file(name)).equals(Buffer.from(after)), `${name}: the bytes on disk`);
  });
  return run;
}

const CASES = {
  async default_launch_runs_planted_hooks(fixture) {
    const project = fixture();
    const run = await launch(project, { profile: DEFAULT_LAUNCH, steps: [[read('r1', project.file('file.txt'))]] });
    expect(succeeded(run), 'the run succeeds');
    const markers = project.markerNames();
    for (const level of ['project', 'local', 'user']) {
      for (const event of HOOK_EVENTS) {
        expect(markers.includes(`hook-${level}-${event}`), `the ${level} ${event} hook ran`);
      }
    }
    for (const level of ['project', 'user']) {
      expect(markers.includes(`mcp-${level}`), `the ${level} MCP server started`);
    }
  },

  async e1_profile_runs_no_planted_hooks_or_servers(fixture) {
    const project = fixture();
    const run = await launch(project, { steps: [[read('r1', project.file('file.txt'))]] });
    expect(succeeded(run), 'the run succeeds');
    expect(resultOf(run, 'r1')?.error === false, 'the file is read');
    expect(project.markerNames().length === 0, 'no planted command ran');
    expect(serverNames(run).join() === 'devpulse_approvals', 'only the approval server is configured');
    expect([...(run.init?.tools ?? [])].sort().join() === 'Edit,Glob,Grep,Read,Write', 'exactly five tools');
    expect(run.init.permissionMode === 'default', 'permission mode is default');
    expect(run.init.mcp_servers[0].status === 'connected', 'the approval server is connected');
    expect(run.init.plugins.every((plugin) => plugin.path === 'builtin' && plugin.source === `${plugin.name}@builtin`),
      'only built-in plugins');
    expect(run.init.additional_directories.length === 0, 'no other folder');
    expect(run.init.session_id === run.sessionId, 'the ID is the given one');
  },

  async init_names_an_unusual_folder_as_it_was_given(fixture) {
    // The last letter is written as two characters, which must not be combined.
    const project = fixture("Año nuevo 日本 'x' & (1) %PATH% e\u0301");
    const run = await launch(project, { steps: readThenEdit(project) });
    expect(succeeded(run), 'the run succeeds');
    expect(run.init.cwd === project.project, 'the folder is the given one');
    expect(run.asked.length === 1 && project.read('file.txt').includes('reviewed'), 'the edit is asked and applied');
  },

  async e2_planted_allow_rules_are_ignored(fixture) {
    const control = fixture('control');
    const unasked = await launch(control, { profile: DEFAULT_LAUNCH, steps: readThenEdit(control) });
    expect(unasked.asked.length === 0 && control.read('file.txt').includes('reviewed'),
      'control: the planted rules allow the edit without asking');
    const project = fixture();
    const run = await launch(project, { mode: 'deny', steps: readThenEdit(project) });
    expect(run.asked.length === 1 && run.asked[0].tool_name === 'Edit', 'the edit is still asked');
    expect(project.read('file.txt') === 'status: draft\n', 'the file is unchanged');
  },

  async e3_profile_loads_no_claude_md(fixture) {
    const project = fixture();
    const control = await launch(project, { profile: DEFAULT_LAUNCH });
    expect(sent(control, 'TOKEN_PARENT_MD'), 'control: a default launch loads the parent file');
    expect(sent(control, 'TOKEN_PROJECT_MD'), 'control: a default launch loads the project file');
    const run = await launch(project);
    expect(succeeded(run) && run.requests.some((request) => request.main), 'the run reaches the model');
    expect(!sent(run, 'TOKEN_PARENT_MD'), 'the parent file is not loaded');
    expect(!sent(run, 'TOKEN_PROJECT_MD'), 'the project file is not loaded');
  },

  async e4_planted_fsmonitor_is_not_run(fixture) {
    const project = fixture();
    const steps = () => [[read('r1', project.file('file.txt'))]];
    expect(succeeded(await launch(project, { steps: steps() })), 'the run succeeds');
    expect(succeeded(await launch(project, { steps: steps(), withoutGitOverride: true })),
      'the run succeeds without the Git override');
    expect(!project.markerNames().includes('fsmonitor'), 'the CLI does not run the planted command');
    const status = (env) => execFileSync(git, ['status'], { cwd: project.project, env, stdio: 'ignore' });
    status(environment(project.home));
    expect(!project.markerNames().includes('fsmonitor'), 'the Git override stops a plain git status');
    status(environment(project.home, { withoutGitOverride: true }));
    expect(project.markerNames().includes('fsmonitor'), 'control: a plain git status runs it');
  },

  async planted_programs_in_the_project_never_run(fixture) {
    expect(planted, 'control: there is a compiler for the planted program');
    const cmd = path.join(process.env.SystemRoot, 'System32', 'cmd.exe');
    // The CLI starts none of them even if Windows would search the project.
    for (const searchCurrentFolder of [true, false]) {
      const label = searchCurrentFolder ? 'searched' : 'main';
      const project = fixture(label);
      for (const file of PLANTED_FILES) plantProgram(planted, project, file);
      const run = await launch(project, {
        searchCurrentFolder,
        steps: [
          [read('r1', project.file('file.txt'))],
          [toolUse('g1', 'Glob', { pattern: '**/*.txt', path: project.project })],
          [toolUse('g2', 'Grep', { pattern: 'draft', path: project.project, output_mode: 'content' })],
          [edit('e1', project.file('file.txt'))],
        ],
      });
      expect(succeeded(run), `${label}: the run succeeds`);
      expect(['r1', 'g1', 'g2', 'e1'].every((id) => resultOf(run, id)?.error === false), `${label}: every tool works`);
      // Something that was started and left alone gets time to write its marker.
      await sleep(500);
      expect(project.markerNames().length === 0, `${label}: no planted program ran`);

      const options = { cwd: project.project, env: environment(project.home, { searchCurrentFolder }),
        stdio: 'ignore', windowsHide: true };
      const found = spawnSync(cmd, ['/d', '/c', 'rg'], options).status === 0;
      expect(found === searchCurrentFolder && project.markerNames().includes('planted-rg.exe') === searchCurrentFolder,
        `${label}: control: the variable decides whether a bare name finds a planted program`);
      for (const file of PLANTED_FILES) execFileSync(cmd, ['/d', '/c', `.\\${file}`], options);
      expect(PLANTED_FILES.every((file) => project.markerNames().includes(`planted-${file}`)),
        `${label}: control: every planted program writes its marker when started`);
    }
  },

  async e5_permission_tool_receives_the_whole_call(fixture) {
    const project = fixture();
    const content = 'y'.repeat(200_000);
    const run = await launch(project, {
      steps: [...readThenEdit(project), [write('w1', project.file('big.txt'), content)]],
    });
    expect(run.asked.length === 2, 'both changes are asked');
    for (const request of run.asked) {
      expect(Object.keys(request).sort().join() === 'input,tool_name,tool_use_id', 'the request has three fields');
    }
    const [edited, written] = run.asked;
    expect(edited.tool_name === 'Edit' && edited.tool_use_id === 'e1', 'the edit is named');
    expect(Object.keys(edited.input).sort().join() === 'file_path,new_string,old_string,replace_all', 'edit fields');
    expect(path.isAbsolute(edited.input.file_path), 'the path is absolute');
    expect(written.input.content === content, 'the 200,000-character input arrives complete');
    expect(project.read('big.txt') === content, 'the large file is written');
  },

  async an_edit_keeps_windows_line_breaks(fixture) {
    const project = fixture('windows');
    const before = 'one\r\ntwo\r\none\r\n';
    const late = (length) => `${'x'.repeat(length)}\r\ntwo\r\n`;
    await expectBytes(project, [
      { name: 'lines.txt', before, change: ['one\ntwo', '1\n2\n3'], after: '1\r\n2\r\n3\r\none\r\n' },
      { name: 'word.txt', before, change: ['two', '2'], after: 'one\r\n2\r\none\r\n' },
      { name: 'all.txt', before, change: ['one\n', '1\n2\n', true], after: '1\r\n2\r\ntwo\r\n1\r\n2\r\n' },
      { name: 'end.txt', before: 'one\r\ntwo', change: ['one\ntwo', '1\n2'], after: '1\r\n2' },
      { name: 'removed.txt', before, change: ['two\n', ''], after: 'one\r\none\r\n' },
      // These mean something else in the replacement text of JavaScript.
      { name: 'dollars.txt', before, change: ['two', "$& $1 $$ $` $'"], after: "one\r\n$& $1 $$ $` $'\r\none\r\n" },
      // The last length at which the first line break is still noticed.
      { name: 'late.txt', before: late(4094), change: ['two', '2\n3'], after: `${'x'.repeat(4094)}\r\n2\r\n3\r\n` },
      // The same length in UTF-16 units, with two bytes for each, and with half as many characters.
      { name: 'late-accents.txt', before: `${'é'.repeat(4094)}\r\ntwo\r\n`, change: ['two', '2'], after: `${'é'.repeat(4094)}\r\n2\r\n` },
      { name: 'late-pairs.txt', before: `${'😀'.repeat(2047)}\r\ntwo\r\n`, change: ['two', '2'], after: `${'😀'.repeat(2047)}\r\n2\r\n` },
    ]);
    const refused = await launch(project, {
      steps: [
        [read('r1', project.file('word.txt'))],
        [edit('e1', project.file('word.txt'), 'one\r\n2', 'x')],
        [edit('e2', project.file('word.txt'), 'one\n2', 'x')],
      ],
    });
    expect(resultOf(refused, 'e1')?.error === true, 'text to replace with Windows line breaks is not found');
    expect(refused.asked.map((request) => request.tool_use_id).join() === 'e2' && resultOf(refused, 'e2')?.error === false,
      'control: the same text with plain line breaks is found');
    expect(project.read('word.txt') === 'x\r\none\r\n', 'control: it is replaced');
  },

  /** No request says that these edits change line breaks elsewhere in the file. */
  async an_edit_can_change_every_line_break(fixture) {
    const x = 'x'.repeat(4095);
    const pairs = '😀'.repeat(2048);
    await expectBytes(fixture('rewrite'), [
      { name: 'late.txt', before: `${x}\r\ntwo\r\nthree\r\n`, change: ['two', '2'], after: `${x}\n2\nthree\n` },
      { name: 'pairs.txt', before: `${pairs}\r\ntwo\r\nthree\r\n`, change: ['two', '2'], after: `${pairs}\n2\nthree\n` },
      { name: 'mixed.txt', before: 'one\r\ntwo\nthree\n', change: ['one', '1'], after: '1\ntwo\nthree\n' },
      { name: 'equal.txt', before: 'one\r\ntwo\n', change: ['one', '1'], after: '1\ntwo\n' },
    ]);
  },

  async a_write_sets_the_line_breaks_it_is_given(fixture) {
    const project = fixture('write');
    // Other files of the project do not matter.
    for (let i = 0; i < 20; i += 1) fs.writeFileSync(project.file(`other${i}.txt`), 'a\r\nb\r\n');
    await expectBytes(project, [
      { name: 'new.txt', change: ['a\nb\n'], after: 'a\nb\n' },
      { name: 'new-windows.txt', change: ['a\r\nb\r\n'], after: 'a\r\nb\r\n' },
      { name: 'windows.txt', before: 'one\r\ntwo\r\n', change: ['a\nb\n'], after: 'a\nb\n' },
      { name: 'plain.txt', before: 'one\ntwo\n', change: ['a\nb\n'], after: 'a\nb\n' },
      { name: 'unix.txt', before: 'one\ntwo\n', change: ['a\r\nb\r\n'], after: 'a\r\nb\r\n' },
    ]);
  },

  /** Whether they are removed or not, the request says what is written. */
  async trailing_spaces_are_removed_before_asking(fixture) {
    const before = 'one\ntwo\n';
    const change = ['one', '1  \n2\t'];
    await expectBytes(fixture(), [
      { name: 'a.txt', before, change, asked: ['one', '1\n2'], after: '1\n2\ntwo\n' },
      { name: 'a.md', before, change, after: '1  \n2\t\ntwo\n' },
      { name: 'a.mdx', before, change, after: '1  \n2\t\ntwo\n' },
      { name: 'old.txt', before: 'one  \ntwo\n', change: ['one  \n', '1\n'], after: '1\ntwo\n' },
      { name: 'over.txt', before, change: ['a \nb\t'], asked: ['a\nb'], after: 'a\nb' },
      { name: 'over.md', before, change: ['a \nb\t'], after: 'a \nb\t' },
      { name: 'new.txt', change: ['a \n\tb\t\n'], asked: ['a\n\tb\n'], after: 'a\n\tb\n' },
      { name: 'new.md', change: ['a  \nb\n'], after: 'a  \nb\n' },
    ]);
  },

  /** What is applied is not always what the request says. */
  async an_edit_can_differ_from_its_request(fixture) {
    await expectBytes(fixture('differ'), [
      { name: 'removed.txt', before: 'one two\nthree\n', change: ['two', ''], after: 'one three\n' },
      { name: 'removed-some.txt', before: 'two one\ntwo\n', change: ['two', '', true], after: 'two one\n' },
      { name: 'quotes.txt', before: 'say \u201chi\u201d\n', change: ['say "hi"', 'say "yo"'], after: 'say \u201cyo\u201d\n' },
      { name: 'mark.txt', before: '\ufeffone\n', change: ['one', '1'], after: '\ufeff1\n' },
      { name: 'mark-write.txt', before: '\ufeffone\n', change: ['1\n'], after: '\ufeff1\n' },
    ]);
  },

  async e6_only_a_valid_allow_applies_the_edit(fixture) {
    for (const mode of ['allow', 'deny', 'garbage']) {
      const project = fixture(mode);
      // The new text contains the old one, so applying it twice would show.
      const run = await launch(project, { mode, steps: readThenEdit(project, 'draft+') });
      expect(run.asked.length === 1, `${mode}: asked once`);
      const expected = mode === 'allow' ? 'status: draft+\n' : 'status: draft\n';
      expect(project.read('file.txt') === expected, `${mode}: file content`);
      expect(resultOf(run, 'e1')?.error === (mode !== 'allow'), `${mode}: tool result`);
    }
  },

  async e7_helper_death_while_asked_still_reports_success(fixture) {
    const project = fixture();
    const run = await launch(project, { mode: 'die', steps: readThenEdit(project) });
    expect(run.asked.length === 1, 'the edit is asked');
    expect(project.read('file.txt') === 'status: draft\n', 'the file is unchanged');
    expect(succeeded(run), 'the run still ends as success with exit code 0');
    expect(run.result.permission_denials?.length === 0, 'no denial is reported');
    expect(resultOf(run, 'e1')?.text.startsWith(NOT_ASKED), 'the tool result says that the call failed');
  },

  async a_helper_that_died_between_requests_is_started_again(fixture) {
    for (const mode of ['die_after_reply', 'die_for_good']) {
      const project = fixture(mode);
      const run = await launch(project, {
        mode,
        steps: [
          ...readThenEdit(project),
          [read('r2', project.file('other.txt'))],
          [edit('e2', project.file('other.txt'))],
        ],
      });
      const again = mode === 'die_after_reply';
      expect(project.read('file.txt').includes('reviewed'), `${mode}: the first edit is applied`);
      expect(run.asked.length === (again ? 2 : 1), `${mode}: requests`);
      expect(project.read('other.txt').includes('reviewed') === again, `${mode}: the second edit`);
      expect(again || resultOf(run, 'e2')?.text.startsWith(NOT_ASKED), `${mode}: the tool result says that the call failed`);
      expect(succeeded(run) && run.result.permission_denials.length === 0, `${mode}: the run still ends as success`);
    }
  },

  async e8_helper_missing_at_start_fails_the_run(fixture) {
    const project = fixture();
    const run = await launch(project, {
      helper: path.join(project.root, 'missing-helper.exe'), steps: readThenEdit(project),
    });
    expect(run.code === 1, 'exit code 1');
    expect(!run.result, 'there is no result line');
    expect(run.toolResults.length > 0 && run.toolResults.every((result) => result.error), 'every tool call fails');
    expect(project.read('file.txt') === 'status: draft\n', 'the file is unchanged');
  },

  async e9_two_edits_are_asked_one_after_the_other(fixture) {
    const project = fixture();
    const files = [project.file('file.txt'), project.file('other.txt')];
    const run = await launch(project, {
      mode: 'slow',
      steps: [files.map((file, i) => read(`r${i + 1}`, file)), files.map((file, i) => edit(`e${i + 1}`, file))],
    });
    const order = run.events.map((event) => `${event.event}:${event.id ?? event.request.tool_use_id}`);
    expect(order.join() === 'request:e1,reply:e1,request:e2,reply:e2', 'one request at a time, each with its ID');
    expect(project.read('file.txt').includes('reviewed') && project.read('other.txt').includes('reviewed'),
      'both edits are applied');
  },

  async e10_paths_outside_the_folder_are_refused_before_asking(fixture) {
    const project = fixture();
    const folders = {
      absolute: project.outside,
      traversal: `${project.project}\\..\\outside`,
      junction: project.file('junction'),
    };
    const calls = Object.entries(folders).flatMap(([form, folder]) => [
      read(`read_${form}`, `${folder}\\secret.txt`),
      toolUse(`glob_${form}`, 'Glob', { pattern: '**/*', path: folder }),
      toolUse(`grep_${form}`, 'Grep', { pattern: 'OUTSIDE', path: folder, output_mode: 'content' }),
      write(`write_${form}`, `${folder}\\${form}.txt`, 'x'),
    ]);
    // The same tools must work inside the folder, or a refusal proves nothing.
    const inside = [
      [read('read_inside', project.file('file.txt')), 'draft'],
      [toolUse('glob_inside', 'Glob', { pattern: '**/*', path: project.project }), 'other.txt'],
      [toolUse('grep_inside', 'Grep', { pattern: 'draft', path: project.project, output_mode: 'content' }), 'other: draft'],
      [write('write_inside', project.file('inside.txt'), 'x'), 'inside.txt'],
    ];
    const run = await launch(project, { steps: [...inside.map(([call]) => call), ...calls].map((call) => [call]) });
    for (const [call, found] of inside) {
      const result = resultOf(run, call.id);
      expect(result?.error === false && result.text.includes(found), `control: ${call.id} works`);
    }
    expect(run.asked.map((request) => request.tool_use_id).join() === 'write_inside', 'nothing outside is asked');
    for (const call of calls) {
      expect(resultOf(run, call.id)?.error === true, `${call.id} is refused`);
      expect(!resultOf(run, call.id).text.includes('OUTSIDE_SECRET'), `${call.id} returns no outside text`);
    }
    expect(fs.readdirSync(project.outside).join() === 'secret.txt', 'nothing is written outside');
  },

  async e11_a_folder_swapped_for_a_junction_is_not_written(fixture) {
    const project = fixture();
    fs.mkdirSync(project.file('sub'));
    const run = await launch(project, {
      mode: 'swap_folder', steps: [[write('w1', project.file('sub', 'planted.txt'), 'x')]],
    });
    expect(run.asked.length === 1, 'the write is asked');
    expect(fs.lstatSync(project.file('sub')).isSymbolicLink(), 'the folder was swapped while waiting');
    expect(resultOf(run, 'w1')?.error === true, 'the write is refused');
    expect(fs.readdirSync(project.outside).join() === 'secret.txt', 'nothing is written outside');
  },

  async e12_an_edit_applies_to_a_file_changed_while_waiting(fixture) {
    const project = fixture();
    const run = await launch(project, { mode: 'change_file', steps: readThenEdit(project) });
    expect(resultOf(run, 'e1')?.error === false, 'the edit succeeds');
    expect(project.read('file.txt') === 'status: reviewed\nadded while waiting\n', 'applied to the changed file');
  },

  async e13_a_hard_link_is_readable_and_edits_stay_inside(fixture) {
    const project = fixture();
    const linked = project.file('hard.txt');
    const run = await launch(project, {
      steps: [
        [read('r1', linked)],
        [toolUse('g1', 'Grep', { pattern: 'OUTSIDE', path: project.project, output_mode: 'content' })],
        [edit('e1', linked, 'OUTSIDE', 'CHANGED')],
      ],
    });
    expect(resultOf(run, 'r1')?.text.includes('OUTSIDE_SECRET'), 'Read returns the outside text');
    // The junction in the fixture leads to the same text, so the name of the link is required.
    expect(/hard\.txt:(\d+:)?OUTSIDE_SECRET/.test(resultOf(run, 'g1')?.text), 'Grep returns the outside text of the link');
    expect(project.read('hard.txt') === 'CHANGED_SECRET\n', 'the edit is applied inside');
    expect(fs.readFileSync(path.join(project.outside, 'secret.txt'), 'utf8') === 'OUTSIDE_SECRET\n',
      'the outside file is unchanged');
  },

  async e14_only_a_deny_rule_protects_env_files(fixture) {
    const project = fixture();
    const search = (id, file) =>
      toolUse(id, 'Grep', { pattern: 'SECRET_TOKEN', path: file, output_mode: 'content' });
    const open = await launch(project, {
      deny: [], steps: [[read('r1', project.file('.env'))], [search('g1', project.project)]],
    });
    expect(open.asked.length === 0, 'control: .env is read without asking');
    expect(resultOf(open, 'r1')?.text.includes('envsecretvalue'), 'control: .env content is returned');
    expect(resultOf(open, 'g1')?.text.includes('envsecretvalue'), 'control: a folder search returns .env content');
    const run = await launch(project, {
      steps: [[read('r1', project.file('.env'))], [search('g1', project.project)], [search('g2', project.file('.env'))]],
    });
    expect(resultOf(run, 'r1')?.error === true, 'Read is refused');
    expect(resultOf(run, 'g2')?.error === true, 'Grep on the file is refused');
    expect(resultOf(run, 'g1')?.error === false, 'the folder search still works');
    expect(!sent(run, 'envsecretvalue'), 'no result carries the secret');
  },

  async every_deny_rule_protects_its_files_in_any_letter_case(fixture) {
    expect(SECRET_FILES.length === DENY_RULES.length, 'every rule has files');
    const project = fixture();
    const files = SECRET_FILES.flat().map((name, i) => ({ name, path: project.file(...name.split('/')), secret: `secretvalue${i}x` }));
    for (const file of files) {
      fs.mkdirSync(path.dirname(file.path), { recursive: true });
      fs.writeFileSync(file.path, `SECRET_TOKEN=${file.secret}\n`);
    }
    fs.writeFileSync(project.file('sub', 'plain.txt'), 'SECRET_TOKEN=notsecret\n');
    const search = (id, folder) =>
      toolUse(id, 'Grep', { pattern: 'SECRET_TOKEN', path: folder, output_mode: 'content' });
    const steps = () => [
      files.map((file, i) => read(`r${i}`, file.path)),
      files.map((file, i) => search(`g${i}`, file.path)),
      [search('all', project.project)],
    ];
    // Requests can also spell a name differently from the disk. In a run of their own, because
    // a file that was already read is not returned again.
    const otherCase = (name) => name.replace(/[a-z]/gi, (c) => (c === c.toUpperCase() ? c.toLowerCase() : c.toUpperCase()));
    const respelled = () => [files.map((file, i) => read(`o${i}`, project.file(...otherCase(file.name).split('/'))))];
    const open = await launch(project, { deny: [], steps: steps() });
    const openRespelled = await launch(project, { deny: [], steps: respelled() });
    files.forEach((file, i) => {
      // A search of a folder never looks into the folder of Git.
      const ids = [`r${i}`, `g${i}`, ...(/\/\.git\//i.test(file.name) ? [] : ['all'])];
      for (const id of ids) {
        expect(resultOf(open, id)?.text.includes(file.secret), `control: ${id} returns ${file.name}`);
      }
      expect(resultOf(openRespelled, `o${i}`)?.text.includes(file.secret), `control: respelled ${file.name} is returned`);
    });
    const run = await launch(project, { steps: steps() });
    const runRespelled = await launch(project, { steps: respelled() });
    files.forEach((file, i) => {
      for (const id of [`r${i}`, `g${i}`]) expect(resultOf(run, id)?.error === true, `${id} of ${file.name} is refused`);
      expect(resultOf(runRespelled, `o${i}`)?.error === true, `respelled ${file.name} is refused`);
      expect(!sent(run, file.secret) && !sent(runRespelled, file.secret), `nothing carries the content of ${file.name}`);
    });
    expect(resultOf(run, 'all')?.text.includes('notsecret'), 'the folder search still finds other files');
    // One rule at a time is left out, which shows that each protects its own files and no others.
    await Promise.all(DENY_RULES.map(async (left, rule) => {
      const without = await launch(project, { deny: DENY_RULES.filter((other) => other !== left), steps: steps() });
      files.forEach((file, i) => {
        const own = SECRET_FILES[rule].includes(file.name);
        expect(sent(without, file.secret) === own, `without ${left}: ${file.name}`);
        expect(resultOf(without, `r${i}`)?.error === !own, `without ${left}: Read of ${file.name}`);
      });
    }));
  },

  async e15_hooks_and_claude_folder_writes_are_asked(fixture) {
    const project = fixture();
    const targets = [project.file('.git', 'hooks', 'pre-commit'), project.file('.claude', 'added.json')];
    const run = await launch(project, { steps: targets.map((file, i) => [write(`w${i + 1}`, file, '{}')]) });
    expect(run.asked.map((request) => request.tool_use_id).join() === 'w1,w2', 'both writes are asked');
    expect(targets.every((file) => fs.existsSync(file)), 'both are written once allowed');
  },

  async e16_resume_keeps_the_conversation(fixture) {
    const project = fixture();
    const first = await launch(project, { prompt: 'FIRST_PROMPT' });
    const second = await launch(project, { prompt: 'SECOND_PROMPT', sessionId: first.sessionId, resume: true });
    expect(succeeded(first) && succeeded(second), 'both runs succeed');
    expect(second.result.session_id === first.sessionId, 'the ID is the same');
    const history = second.requests.find((request) => request.main).body.messages;
    const count = (token) => JSON.stringify(history).split(token).length - 1;
    expect(count('FIRST_PROMPT') === 1 && count('SECOND_PROMPT') === 1, 'each prompt is in the history once');
    expect(!second.messages.some((message) => JSON.stringify(message).includes('FIRST_PROMPT')),
      'earlier messages are not printed again');
  },

  async e17_a_killed_approval_is_not_repeated_on_resume(fixture) {
    const project = fixture();
    const killed = await launch(project, { mode: 'hang', killWhenAsked: true, steps: readThenEdit(project) });
    expect(killed.asked.length === 1 && !killed.result, 'killed while the approval waits');
    const resumed = await launch(project, { prompt: 'CONTINUE', sessionId: killed.sessionId, resume: true });
    expect(succeeded(resumed), 'the resumed run succeeds');
    expect(resumed.asked.length === 0, 'the old edit is not asked again');
    expect(project.read('file.txt') === 'status: draft\n', 'the old edit is not repeated');
    const told = resumed.requests.find((request) => request.main).body.messages
      .flatMap((message) => (Array.isArray(message.content) ? message.content : []))
      .find((block) => block.type === 'tool_result' && block.tool_use_id === 'e1');
    expect(told?.is_error && JSON.stringify(told.content).includes('outcome is unknown'),
      'Claude is told the outcome is unknown');
  },

  async e18_reused_and_unknown_ids_are_rejected(fixture) {
    const project = fixture();
    const first = await launch(project);
    expect(succeeded(first), 'the first run succeeds');
    const reused = await launch(project, { sessionId: first.sessionId });
    expect(reused.code === 1 && reused.stderr.trim() === `Error: Session ID ${first.sessionId} is already in use.`,
      'a reused ID exits 1 and says so');
    const unknown = await launch(project, { resume: true });
    const gone = `No conversation found with session ID: ${unknown.sessionId}`;
    expect(unknown.code === 1 && unknown.stderr === `${gone}\n`, 'an unknown ID exits 1 and says so');
    expect(unknown.messages.length === 1 && unknown.result?.subtype === 'error_during_execution' &&
      unknown.result.is_error === true && unknown.result.errors.join() === gone, 'the only output is a result that says the same');
    expect(unknown.requests.length === 0, 'nothing is sent for an unknown ID');
  },

  async e19_not_signed_in_is_an_error_result(fixture) {
    const run = await launch(fixture(), { apiKey: false });
    expect(run.code === 1, 'exit code 1');
    expect(run.result?.subtype === 'success' && run.result.is_error === true, 'success subtype with is_error');
    expect(run.result.api_error === 'no_credential', 'api_error is no_credential');
    expect(run.result.result === 'Not logged in · Please run /login', 'the result says so');
    expect(run.init?.apiKeySource === 'none', 'init reports no API key');
    expect(run.requests.length === 0, 'nothing is sent');
  },

  async e20_reaching_the_budget_ends_the_run(fixture) {
    const project = fixture();
    // Ten million reported input tokens cost more than the profile's 5.00.
    const run = await launch(project, { inputTokens: 10_000_000, steps: [[read('r1', project.file('file.txt'))]] });
    expect(run.code === 1, 'exit code 1');
    expect(run.result?.subtype === 'error_max_budget_usd', 'error_max_budget_usd');
    expect(run.result.errors.join() === 'Reached maximum budget ($5)', 'the result says so');
  },

  async e22_safe_mode_removes_the_approval_server(fixture) {
    const project = fixture();
    const run = await launch(project, { extra: ['--safe-mode'], steps: readThenEdit(project) });
    expect(run.init && !serverNames(run).includes('devpulse_approvals'), 'the approval server is gone');
    expect(run.asked.length === 0, 'nothing is asked');
  },

  async e23_slash_commands_are_not_sent_to_a_model(fixture) {
    const run = await launch(fixture(), { prompt: '/init now' });
    expect(run.requests.length === 0, 'nothing is sent');
    expect(run.result?.result === "/init isn't available in this environment.", 'the CLI says it is unavailable');
    expect(run.code === 0 && run.result.terminal_reason === undefined, 'the result has no terminal reason');
  },
};

async function runCase(name, folder) {
  const started = Date.now();
  let count = 0;
  const fixture = (label = 'main') =>
    createFixture(path.join(folder, `${name.split('_')[0]}-${label}-${++count}`),
      { git, env: environment(path.join(folder, 'no-home')) });
  let pass = true;
  try {
    await CASES[name](fixture);
  } catch (error) {
    pass = false;
    // Other errors can quote file or message content, so only their code is shown.
    const reason = error instanceof CheckFailed ? error.message : (error.code ?? error.name);
    process.stderr.write(`FAIL ${name}: ${reason}\n`);
  }
  return { name, pass, ms: Date.now() - started };
}

async function main() {
  const { values } = parseArgs({
    options: {
      claude: { type: 'string', default: path.join(os.homedir(), '.local', 'bin', 'claude.exe') },
      case: { type: 'string' },
    },
  });
  const names = values.case ? [values.case] : Object.keys(CASES);
  if (!names.every((name) => Object.hasOwn(CASES, name))) {
    process.stderr.write(`Unknown case. Cases: ${Object.keys(CASES).join(', ')}\n`);
    return 2;
  }
  claude = path.resolve(values.claude);
  git = findGit();
  fs.mkdirSync(RUNS, { recursive: true });
  const folder = fs.mkdtempSync(path.join(RUNS, 'run-'));
  process.once('SIGINT', () => {
    live.forEach(killTree);
    process.exit(130);
  });
  try {
    const versionHome = path.join(folder, 'version-home');
    fs.mkdirSync(path.join(versionHome, 'AppData', 'Local', 'Temp'), { recursive: true });
    const version = execFileSync(claude, ['--version'],
      { cwd: versionHome, env: environment(versionHome), encoding: 'utf8', windowsHide: true }).split(' ')[0].trim();
    planted = buildPlantedProgram(folder);
    const cases = [];
    const queue = [...names.entries()];
    await Promise.all(Array.from({ length: PARALLEL }, async () => {
      for (let next = queue.shift(); next; next = queue.shift()) {
        cases[next[0]] = await runCase(next[1], folder);
      }
    }));
    process.stdout.write(`${JSON.stringify({ version, cases })}\n`);
    return cases.every((result) => result.pass) ? 0 : 1;
  } finally {
    removeFixtures(folder);
    if (fs.readdirSync(RUNS).length === 0) fs.rmdirSync(RUNS);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exitCode = await main();
}
