import assert from 'node:assert/strict';
import { test } from 'node:test';
import { verify, verifyRun, type Job } from './release-ci.ts';

const repo = 'owner/repo';
const commit = 'a'.repeat(64);
const tree = 'b'.repeat(64);
const head = { sha: 'c'.repeat(64), ref: 'release/1.2.3', repo: { full_name: repo } };
const success = { status: 'completed', conclusion: 'success' };
const fork = { full_name: 'fork/repo' };

// The jobs of a release pull request run, written out so that a change to the gate's own list shows here.
// Each entry: the job, the steps that ran, the steps its conditions skip.
const playwright = 'Install the Playwright browsers';
const share = 'Share the wasm32 modules and their JavaScript APIs';
const lldb = 'Test with lldb';
const traces = 'Keep the traces of the trace check';
const changes = 'Check for changes to Kani inputs';
const decoder = 'Every instruction word through the decoder';
const pack = 'Pack and lint the packages with the modules with compiled code';
const configure = 'Configure the full comparison';
const jobTable: [string, string[], string[]][] = [
  ['lint', ['Verify the tested tree of pull request 1', 'Test the release gate', 'hk check'], []],
  ['generated', ['Regenerate and compare'], []],
  ['AArch64 corpus', [configure, 'Build and generate the corpus', 'Share the corpus and executables'], []],
  ['AArch64 coverage and replays', [configure, 'Check coverage and replay native and wasm32'], []],
  ['Native and wasm32 core-file interchange', ['Resume each program in both directions'], []],
  ['wasm32 JavaScript tests on Node 24.19.0', ['Test on Node 24.19.0'], []],
  ['debug assertions on ubuntu-24.04-arm', ['Unit tests with debug assertions', 'Check trace controls'], [traces]],
  ['wasi32 on ubuntu-24.04', ['Test'], [playwright, lldb, share]],
  ['wasm32 on ubuntu-24.04', ['Test'], [lldb]],
  ['wasm64 on ubuntu-24.04', ['Test'], [lldb, share]],
  ['native on ubuntu-24.04', ['Test', lldb], [playwright, share]],
  ['native on ubuntu-24.04-arm', ['Test', lldb], [playwright, share]],
  ['kani on ubuntu-24.04', ['Kani'], [changes, 'Miri', decoder]],
  ['kani on ubuntu-24.04-arm', ['Kani'], [changes, 'Miri', decoder]],
  ['miri on ubuntu-24.04', ['Miri'], [changes, 'Kani', decoder]],
  ['miri on ubuntu-24.04-arm', ['Miri'], [changes, 'Kani', decoder]],
  ['decoder on ubuntu-24.04', [decoder], [changes, 'Kani', 'Miri']],
  ['decoder on ubuntu-24.04-arm', [decoder], [changes, 'Kani', 'Miri']],
  ['build compiled code wasm32 on ubuntu-24.04', ['Configure and build', pack], []],
  ['build compiled code wasm32 on ubuntu-24.04-arm', ['Configure and build', pack], []],
  ['build compiled code wasm64 on ubuntu-24.04', ['Configure and build'], [pack]],
  ['build compiled code wasm64 on ubuntu-24.04-arm', ['Configure and build'], [pack]],
  ['compiled code wasm32 on ubuntu-24.04 (core)', ['Test'], [playwright, traces]],
  ['compiled code wasm32 on ubuntu-24.04 (float)', ['Test'], [playwright, traces]],
  ['compiled code wasm32 on ubuntu-24.04 (other)', ['Test'], [traces]],
  ['compiled code wasm32 on ubuntu-24.04-arm (core)', ['Test'], [playwright, traces]],
  ['compiled code wasm32 on ubuntu-24.04-arm (float)', ['Test'], [playwright, traces]],
  ['compiled code wasm32 on ubuntu-24.04-arm (other)', ['Test'], [traces]],
  ['compiled code wasm64 on ubuntu-24.04 (core)', ['Test'], [playwright, traces]],
  ['compiled code wasm64 on ubuntu-24.04 (float)', ['Test'], [playwright, traces]],
  ['compiled code wasm64 on ubuntu-24.04 (other)', ['Test'], [traces]],
  ['compiled code wasm64 on ubuntu-24.04-arm (core)', ['Test'], [playwright, traces]],
  ['compiled code wasm64 on ubuntu-24.04-arm (float)', ['Test'], [playwright, traces]],
  ['compiled code wasm64 on ubuntu-24.04-arm (other)', ['Test'], [traces]],
  ['release gate', ['Require successful dependencies', 'Check the jobs of this run'], []],
];

for (let shard = 1; shard <= 4; shard++) {
  jobTable.push([`TLC models shard ${shard}`, ['Check standalone models'], []]);
}

for (let shard = 0; shard < 16; shard++) {
  jobTable.push([`AArch64 comparison shard ${shard}`, [configure, 'Probe host features', 'Compare with hardware', 'Share comparison results'], []]);
}

for (const suite of ['gvisor', 'ltp']) {
  for (let shard = 1; shard <= 8; shard++) {
    jobTable.push([`${suite} syscall shard ${shard}`, ['Test the shard', 'Upload syscall results'], ['Save suite archives']]);
  }
}

function fixture() {
  const comparison = { status: 'ahead', merge_base_commit: { sha: commit }, base_commit: { sha: commit, commit: { tree: { sha: tree } } } };
  const pr = {
    number: 1, merged_at: '2026-01-01T00:00:00Z' as string | null, merge_commit_sha: commit,
    head: { ...head }, base: { ref: 'main', repo: { full_name: repo } },
  };
  const run = {
    ...success, id: 2, path: '.github/workflows/ci.yml', event: 'pull_request', head_repository: { full_name: repo } as typeof fork | null,
    head_sha: head.sha, head_branch: head.ref, head_commit: { id: head.sha, tree_id: tree },
  };
  const jobs: Job[] = jobTable.map(([name, ran, skipped]) => ({
    ...success,
    name,
    steps: [
      ...['Set up job', ...ran].map(step => ({ ...success, name: step })),
      ...skipped.map(step => ({ status: 'completed', conclusion: 'skipped', name: step })),
    ],
  }));
  return { comparison, pulls: [pr], pr, runs: [run], run, jobs, jobLists: new Map<number, Job[]>() };
}

type Fixture = ReturnType<typeof fixture> & { total_count?: number };
function check(change: (data: Fixture) => void = () => {}) {
  const data: Fixture = fixture();
  change(data);
  const jobsPath = (id: number) => `actions/runs/${id}/jobs?filter=latest&per_page=100`;
  const responses = new Map<string, unknown>([
    [`compare/${commit}...refs/heads/main?per_page=1`, data.comparison],
    [`commits/${commit}/pulls?per_page=100`, data.pulls],
    [`actions/workflows/ci.yml/runs?event=pull_request&head_sha=${head.sha}&per_page=100`, { workflow_runs: data.runs }],
    [jobsPath(data.run.id), { jobs: data.jobs, total_count: data.total_count ?? data.jobs.length }],
    ...Array.from(data.jobLists, ([id, jobs]): [string, unknown] => [jobsPath(id), { jobs, total_count: jobs.length }]),
  ]);
  return verify(repo, commit, path => {
    assert(responses.has(path), `Unexpected request: ${path}`);
    return responses.get(path);
  });
}

const job = (data: Fixture, name: string) => data.jobs.find(item => item.name === name)!;

test('a squash on main has the tested tree', () => {
  assert.equal(check(), 2);
  assert.equal(check(({ comparison }) => { comparison.status = 'identical'; }), 2);
});

test('the tagged commit must be on main', () => {
  assert.throws(() => check(({ comparison }) => { comparison.status = 'diverged'; }), /on main/);
  assert.throws(() => check(({ comparison }) => { comparison.merge_base_commit.sha = head.sha; }), /on main/);
  assert.throws(() => check(({ comparison }) => { comparison.base_commit.sha = head.sha; }));
  assert.throws(() => verify(repo, commit, () => { throw Error('API error'); }), /API error/);
});

test('one merged release pull request of this repository produced the commit', () => {
  const changesToPr: ((data: Fixture) => void)[] = [
    ({ pr }) => { pr.merged_at = null; },
    ({ pr }) => { pr.merge_commit_sha = head.sha; },
    ({ pr }) => { pr.base.repo = fork; },
    ({ pr }) => { pr.base.ref = 'other'; },
    ({ pr }) => { pr.head.repo = fork; },
    ({ pr }) => { pr.head.ref = 'feat/x'; },
    ({ pulls, pr }) => { pulls.push(pr); },
  ];
  for (const change of changesToPr) {
    assert.throws(() => check(change), /release pull request merged/);
  }
});

test('the run belongs to the pull request and tested the tagged tree', () => {
  const changesToRun: ((data: Fixture) => void)[] = [
    ({ run }) => { run.status = 'in_progress'; },
    ({ run }) => { run.conclusion = 'failure'; },
    ({ run }) => { run.conclusion = 'neutral'; },
    ({ run }) => { run.event = 'push'; },
    ({ run }) => { run.path = '.github/workflows/other.yml'; },
    ({ run }) => { run.head_repository = fork; },
    ({ run }) => { run.head_branch = 'release/other'; },
    ({ run }) => { run.head_sha = commit; },
    ({ run }) => { run.head_commit.id = commit; },
    ({ runs }) => { runs.pop(); },
  ];
  for (const change of changesToRun) {
    assert.throws(() => check(change), /successful release/);
  }
  assert.throws(() => check(({ run }) => { run.head_commit.tree_id = commit; }), /tested tree/);
});

test('newer runs of others on the same head do not hide the run', () => {
  assert.equal(check(({ runs, run }) => {
    runs.unshift({ ...run, id: 3, conclusion: 'action_required', head_repository: fork });
    runs.unshift({ ...run, id: 4, head_repository: null });
    runs.unshift({ ...run, id: 5, head_branch: 'release/other' });
  }), 2);
  assert.equal(check(({ runs, run, jobLists }) => {
    runs.unshift({ ...run, id: 3, conclusion: 'failure' });
    jobLists.set(3, [{ ...success, name: 'lint', steps: [{ ...success, name: 'Verify the tested tree of pull request 12' }] }]);
  }), 2);
});

test('a newer failed run of the pull request is not passed over', () => {
  assert.throws(() => check(({ runs, run, jobLists }) => {
    runs.unshift({ ...run, id: 3, conclusion: 'failure' });
    jobLists.set(3, []);
  }), /successful release/);
});

test('a green run cannot omit or add a job', () => {
  for (const [name] of jobTable) {
    assert.throws(() => check(data => { data.jobs = data.jobs.filter(item => item.name !== name); }), /Missing jobs/, name);
  }
  assert.throws(() => check(({ jobs }) => { jobs.push({ ...success, name: 'new', steps: [] }); }), /unsuccessful job/);
  assert.throws(() => check(({ jobs }) => { jobs.push(jobs[0]); }), /unsuccessful job/);
  for (const conclusion of ['skipped', 'neutral', 'cancelled', 'failure']) {
    assert.throws(() => check(({ jobs }) => { jobs[0].conclusion = conclusion; }), /unsuccessful job/);
  }
  assert.throws(() => check(data => { data.total_count = data.jobs.length + 1; }), /Incomplete/);
});

test('a green job cannot omit or skip a step', () => {
  for (const [name, ran] of jobTable) {
    for (const step of ran) {
      assert.throws(() => check(data => {
        job(data, name).steps = job(data, name).steps.filter(item => item.name !== step);
      }), /Missing successful step/, `${name} / ${step}`);
    }
  }
  assert.throws(() => check(data => {
    job(data, 'kani on ubuntu-24.04').steps.find(step => step.name === 'Kani')!.conclusion = 'skipped';
  }), /Kani/);
  assert.throws(() => check(data => {
    job(data, 'generated').steps.push({ status: 'completed', conclusion: 'skipped', name: 'New check' });
  }), /generated \/ New check/);
  assert.throws(() => check(data => {
    job(data, 'generated').steps.push({ status: 'completed', conclusion: 'failure', name: 'New check' });
  }), /generated \/ New check/);
});

test('the release pull request run checks its own jobs against the list', () => {
  function run(change: (jobs: Job[]) => void = () => {}) {
    const { jobs } = fixture();
    const gate = jobs.find(item => item.name === 'release gate')!;
    Object.assign(gate, { status: 'in_progress', conclusion: null });
    change(jobs);
    return verifyRun(1, 7, path => {
      assert.equal(path, 'actions/runs/7/jobs?filter=latest&per_page=100');
      return { jobs, total_count: jobs.length };
    });
  }
  run();
  assert.throws(() => run(jobs => { jobs.shift(); }), /Missing jobs: lint/);
  assert.throws(() => run(jobs => { jobs.push({ ...success, name: 'new', steps: [] }); }), /unsuccessful job: new/);
  assert.throws(() => run(jobs => { jobs[0].status = 'in_progress'; }), /unsuccessful job: lint/);
  for (const conclusion of ['skipped', 'cancelled', 'failure']) {
    assert.throws(() => run(jobs => {
      jobs.find(item => item.name === 'TLC models shard 4')!.conclusion = conclusion;
    }), /unsuccessful job: TLC models shard 4/);
  }
  assert.throws(() => run(jobs => { jobs[1].steps.pop(); }), /Missing successful step/);
});
