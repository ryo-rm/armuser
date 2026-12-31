import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';

type Api = (path: string, filter?: string) => unknown;
type Result = { status: string; conclusion: string | null };
type Step = Result & { name: string };
export type Job = Step & { steps: Step[] };
type JobList = { total_count: number; jobs: Job[] };
type Comparison = { status: string; merge_base_commit: { sha: string }; base_commit: { sha: string; commit: { tree: { sha: string } } } };
type Branch = { ref: string; repo: { full_name: string } };
type Pull = { number: number; merged_at: string | null; merge_commit_sha: string; base: Branch; head: Branch & { sha: string } };
type Run = Result & {
  id: number; path: string; event: string; head_repository: Branch['repo'] | null;
  head_branch: string; head_sha: string; head_commit: { id: string; tree_id: string };
};

// A successful run can contain skipped jobs and steps. For each job, name the steps that must succeed and the only ones its conditions may skip.
function requiredJobs(number: number) {
  const playwright = 'Install the Playwright browsers';
  const share = 'Share the wasm32 modules and their JavaScript APIs';
  const traces = 'Keep the traces of the trace check';
  const pack = 'Pack and lint the packages with the modules with compiled code';
  const configure = 'Configure the full comparison';
  const job = (steps: string[], skips: string[] = []) => ({ steps, skips });
  const jobs = new Map([
    ['lint', job([treeStep + number, 'Test the release gate', 'hk check'])],
    ['generated', job(['Regenerate and compare'])],
    ['AArch64 corpus', job([configure, 'Build and generate the corpus', 'Share the corpus and executables'])],
    ['AArch64 coverage and replays', job([configure, 'Check coverage and replay native and wasm32'])],
    [gate, job(['Require successful dependencies', 'Check the jobs of this run'])],
    ['Native and wasm32 core-file interchange', job(['Resume each program in both directions'])],
    ['wasm32 JavaScript tests on Node 24.19.0', job(['Test on Node 24.19.0'])],
    ['debug assertions on ubuntu-24.04-arm', job(['Unit tests with debug assertions', 'Check trace controls'], [traces])],
    ['wasi32 on ubuntu-24.04', job(['Test'], [playwright, 'Test with lldb', share])],
    ['wasm32 on ubuntu-24.04', job(['Test'], ['Test with lldb'])],
    ['wasm64 on ubuntu-24.04', job(['Test'], ['Test with lldb', share])],
  ]);
  for (let shard = 1; shard <= 4; shard++) {
    jobs.set(`TLC models shard ${shard}`, job(['Check standalone models']));
  }
  for (let shard = 0; shard < 16; shard++) {
    jobs.set(`AArch64 comparison shard ${shard}`, job([configure, 'Probe host features', 'Compare with hardware', 'Share comparison results']));
  }
  const proofs = { kani: 'Kani', miri: 'Miri', decoder: 'Every instruction word through the decoder' };
  for (const os of ['ubuntu-24.04', 'ubuntu-24.04-arm']) {
    jobs.set(`native on ${os}`, job(['Test', 'Test with lldb'], [playwright, share]));
    for (const [check, step] of Object.entries(proofs)) {
      const others = Object.values(proofs).filter(name => name !== step);
      jobs.set(`${check} on ${os}`, job([step], ['Check for changes to Kani inputs', ...others]));
    }
    for (const preset of ['wasm32', 'wasm64']) {
      jobs.set(`build compiled code ${preset} on ${os}`,
        preset === 'wasm32' ? job(['Configure and build', pack]) : job(['Configure and build'], [pack]));
      for (const part of ['core', 'float', 'other']) {
        jobs.set(`compiled code ${preset} on ${os} (${part})`,
          job(['Test'], part === 'other' ? [traces] : [playwright, traces]));
      }
    }
  }
  for (const suite of ['gvisor', 'ltp']) {
    for (let shard = 1; shard <= 8; shard++) {
      jobs.set(`${suite} syscall shard ${shard}`, job(['Test the shard', 'Upload syscall results'], ['Save suite archives']));
    }
  }
  return jobs;
}

function passed(item: Result) {
  return item.status === 'completed' && item.conclusion === 'success';
}

const objectId = /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/;
const treeStep = 'Verify the tested tree of pull request ';
// The job of ci.yml that runs verifyRun.
const gate = 'release gate';

const jobsPath = (id: number) => `actions/runs/${id}/jobs?filter=latest&per_page=100`;

// A second pull request from the branch has runs on the same head. Its lint job names its number.
function ofOtherPull({ jobs }: JobList, number: number) {
  return jobs.some(job => job.name === 'lint' &&
    job.steps.some(step => step.name.startsWith(treeStep) && step.name !== treeStep + number));
}

function checkJobs(number: number, { total_count, jobs }: JobList, running?: string) {
  const required = requiredJobs(number);
  if (running) required.delete(running);
  assert.equal(jobs.length, total_count, 'Incomplete CI job list');
  for (const job of jobs) {
    if (job.name === running) continue;
    const expected = required.get(job.name);
    assert(expected && passed(job), `Unexpected or unsuccessful job: ${job.name}`);
    const { steps, skips } = expected;
    for (const name of steps) {
      assert(job.steps.some(step => step.name === name && passed(step)), `Missing successful step: ${job.name} / ${name}`);
    }
    for (const step of job.steps) {
      assert(passed(step) || (step.status === 'completed' && step.conclusion === 'skipped' && skips.includes(step.name)),
        `Unexpected or unsuccessful step: ${job.name} / ${step.name}`);
    }
    required.delete(job.name);
  }
  assert.equal(required.size, 0, `Missing jobs: ${[...required.keys()].join(', ')}`);
}

// The release pull request run compares itself with the list, so that drift from ci.yml shows before the tag.
export function verifyRun(number: number, id: number, api: Api): void {
  assert(Number.isSafeInteger(number) && number > 0 && Number.isSafeInteger(id) && id > 0);
  checkJobs(number, api(jobsPath(id)) as JobList, gate);
}

export function verify(repo: string, commit: string, api: Api): number {
  // A squash changes the commit ID. The tagged commit must still be reachable from main.
  assert.match(commit, objectId);
  // The first page can include the entire patch even with a single commit per page.
  const comparison = api(`compare/${commit}...refs/heads/main?per_page=1`, 'del(.files, .commits)') as Comparison;
  assert(['identical', 'ahead'].includes(comparison.status) && comparison.merge_base_commit.sha === commit,
    'The tagged commit is not on main');
  assert.equal(comparison.base_commit.sha, commit);
  const tree = comparison.base_commit.commit.tree.sha;
  assert.match(tree, objectId);

  const pulls = (api(`commits/${commit}/pulls?per_page=100`) as Pull[]).filter(pr =>
    pr.merged_at && pr.merge_commit_sha === commit && pr.base.repo.full_name === repo &&
    pr.base.ref === 'main' && pr.head.repo.full_name === repo && pr.head.ref.startsWith('release/'));
  assert.equal(pulls.length, 1, 'Expected one release pull request merged into main');
  const [{ number, head }] = pulls;
  assert(Number.isSafeInteger(number) && number > 0);
  assert.match(head.sha, objectId);

  // The lint job compares the synthetic merge checked out by CI with this head.
  // Forks can run ci.yml on the same commit: only the runs of the release branch count, the newest first.
  const runs = (api(`actions/workflows/ci.yml/runs?event=pull_request&head_sha=${head.sha}&per_page=100`) as { workflow_runs: Run[] }).workflow_runs
    .filter(run => run.head_repository?.full_name === repo && run.head_branch === head.ref);
  let run: Run | undefined, list: JobList | undefined;
  for (run of runs) {
    assert(Number.isSafeInteger(run.id) && run.id > 0);
    list = api(jobsPath(run.id)) as JobList;
    if (!ofOtherPull(list, number)) break;
    run = undefined;
  }
  assert(run && list && passed(run) && run.event === 'pull_request' && run.path === '.github/workflows/ci.yml' &&
    run.head_sha === head.sha && run.head_commit.id === head.sha, 'Missing successful release pull request CI');
  assert.equal(run.head_commit.tree_id, tree, 'The tested tree differs from the tagged tree');
  checkJobs(number, list);
  return run.id;
}

if (import.meta.main) {
  const { COMMIT, GITHUB_REPOSITORY, GITHUB_RUN_ID, PR_NUMBER } = process.env;
  assert(GITHUB_REPOSITORY);
  const api: Api = (path, filter = '.') =>
    JSON.parse(execFileSync('gh', ['api', '--jq', filter, `repos/${GITHUB_REPOSITORY}/${path}`], { encoding: 'utf8' }));
  if (process.argv[2] === 'run') {
    verifyRun(Number(PR_NUMBER), Number(GITHUB_RUN_ID), api);
    console.log(`The jobs of CI run ${GITHUB_RUN_ID} match the release gate`);
  } else {
    assert(COMMIT);
    const id = verify(GITHUB_REPOSITORY, COMMIT, api);
    console.log(`CI run ${id} passed on the tree of ${COMMIT}`);
  }
}
