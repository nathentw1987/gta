const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { test } = require('node:test');

const script = execFileSync('ruby', ['-ryaml', '-e', `
  steps = YAML.load_file(ARGV.fetch(0)).fetch("jobs").fetch("pr-guardrails").fetch("steps")
  print steps.find { |step| step["uses"].to_s.start_with?("actions/github-script@") }.fetch("with").fetch("script")
`, '.github/workflows/pr-guardrails.yml'], { encoding: 'utf8' });
const runGuardrails = new Function('context', 'github', 'core', 'return (async () => {\n' + script + '\n})();');

const local = { number: 3, base: { repo: { id: 2 } } };
const upstream = { number: 17, base: { repo: { id: 1 } } };
const head = { sha: 'abc', ref: 'topic', repo: { id: 2 } };

async function selectedPR(associations, open = [], repository = { id: 2 }) {
  const result = [];
  const context = {
    repo: { owner: 'fork', repo: 'example' },
    payload: {
      repository,
      workflow_run: {
        head_sha: head.sha, head_branch: head.ref, head_repository: head.repo, pull_requests: associations,
      },
    },
  };
  // Stop at the first PR lookup. These tests exercise selection without labeling or commenting.
  const selected = new Error('selected PR');
  const pulls = {
    list() {},
    get({ owner, repo, pull_number }) {
      assert.deepEqual([owner, repo], ['fork', 'example']);
      result.push(pull_number);
      throw selected;
    },
  };
  const github = {
    rest: { pulls },
    paginate: async (endpoint, params) => {
      assert.equal(endpoint, pulls.list);
      assert.deepEqual([params.owner, params.repo, params.state], ['fork', 'example', 'open']);
      return open;
    },
  };
  try {
    await runGuardrails(context, github, { info() {} });
  } catch (error) {
    if (error !== selected) throw error;
  }
  return result;
}

test('an upstream association before the fork PR still selects the fork PR', async () => {
  assert.deepEqual(await selectedPR([upstream, local]), [local.number]);
});

test('a missing local association uses the unique matching open head in the fork', async () => {
  const open = [
    { number: 5, head: { ...head, ref: 'other' } },
    { number: 6, head: { ...head, repo: { id: 7 } } },
    { number: 8, head },
  ];
  assert.deepEqual(await selectedPR([upstream], open), [8]);
  assert.deepEqual(await selectedPR([], open), [8]);
});

test('unmatched or ambiguous local heads produce no PR lookup', async () => {
  assert.deepEqual(await selectedPR([upstream]), []);
  assert.deepEqual(await selectedPR([], [{ number: 4, head }, { number: 8, head }]), []);
});

test('missing repository identity falls back to an open PR in this repository', async () => {
  const unscoped = { number: 12 };
  assert.deepEqual(await selectedPR([unscoped], [{ number: 8, head }], null), [8]);
  assert.deepEqual(await selectedPR([unscoped], [], {}), []);
});

test('multiple explicit local PRs never select an unrelated PR with the same head', async () => {
  const otherLocal = { ...local, number: 4 };
  assert.deepEqual(await selectedPR([local, otherLocal], [{ number: 8, head }]), []);
});
