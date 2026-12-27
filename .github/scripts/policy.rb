# Frozen privilege boundaries that a syntax checker cannot infer. Use Ruby's
# standard YAML reader to inspect the effective jobs, including YAML aliases.
require 'yaml'

def assert_policy(ok, reason)
  abort "Workflow policy failed: #{reason}" unless ok
end

def read_config(path)
  YAML.safe_load(File.read(".github/#{path}"), aliases: true)
end

ci = read_config('workflows/ci.yml')
release = read_config('workflows/release.yml')
validate = read_config('actions/validate/action.yml').fetch('runs').fetch('steps')
readonly = { 'contents' => 'read' }
secret = /\bsecrets\b/i

# Matrix construction, selector tests and tool preparation all invoke Cargo.
# Require setup immediately after checkout, including indirect invocations.
[ci['jobs']['plan'], ci['jobs']['policy'], release['jobs']['prepare']].each do |job|
  checkout, setup = job.fetch('steps')
  assert_policy(job['runs-on'] == 'ubuntu-24.04' && checkout['uses']&.start_with?('actions/checkout@') &&
                setup['run'] == '.github/scripts/toolchain.sh x86_64-unknown-linux-gnu', 'missing pinned host tools')
end
assert_policy(validate.first['run'] == '.github/scripts/toolchain.sh "$TARGET"' &&
              validate.first.dig('env', 'TARGET') == '${{ inputs.target }}', 'missing native toolchain check')
[ci['jobs']['validate'], release['jobs']['native']].each do |job|
  checkout, action = job.fetch('steps')
  assert_policy(job['runs-on'] == '${{ matrix.runner }}' && checkout['uses']&.start_with?('actions/checkout@') &&
                action['uses'] == './.github/actions/validate' && action.dig('with', 'target') == '${{ matrix.target }}',
                'unvalidated native runner')
end

[ci, release].each do |workflow|
  assert_policy(workflow['permissions'] == readonly, 'workflow must start read-only')
  assert_policy(!workflow.to_s.include?('pull_request_target'), 'unsafe trigger')
  steps = workflow['jobs'].values.flat_map { |j| j.fetch('steps') }
  assert_policy(steps.none? { |step| step['uses']&.start_with?('actions/cache@') }, 'cache outside plugin validation')
  (steps + validate).each do |step|
    action = step['uses']
    assert_policy(!step.key?('continue-on-error') && (!step.key?('if') || action&.start_with?('actions/cache@')),
                  'skippable or ignored validation step')
    next unless action && action != './.github/actions/validate'

    assert_policy(action.match?(%r{\Aactions/(checkout|cache|upload-artifact|download-artifact)@[a-f0-9]{40}\z}), 'unreviewed or floating action')
    inputs = step.fetch('with')
    if action.start_with?('actions/checkout@')
      assert_policy(inputs['persist-credentials'] == false && (inputs.keys - %w[persist-credentials fetch-depth]).empty?,
                    'retained credentials or redirected checkout')
    elsif action.start_with?('actions/download-artifact@')
      assert_policy(inputs['digest-mismatch'] == 'error' && !inputs['merge-multiple'] &&
                    !inputs['repository'] && !inputs['run-id'] && !inputs['github-token'] &&
                    (inputs['name'] || inputs['pattern'] == 'native-${{ github.run_id }}-${{ github.run_attempt }}-*'),
                    'unbound artifact download')
    elsif action.start_with?('actions/upload-artifact@')
      assert_policy(inputs['if-no-files-found'] == 'error' && !inputs['path'].include?('*'), 'unbound artifact upload')
    end
  end
end

assert_policy(![ci, validate].to_s.match?(secret) && !ci.to_s.match?(/release-signing|contents.*write/),
              'privileges in ordinary CI')
events = ci['on'] || ci[true]
assert_policy(events.keys.sort == %w[pull_request push workflow_dispatch] && events['pull_request'].nil? &&
              events['push'] == { 'branches' => ['main'] }, 'CI trigger or paths filter')
jobs = ci.fetch('jobs')
required = jobs.fetch('required')
results = { 'PLAN' => '${{ needs.plan.result }}', 'POLICY' => '${{ needs.policy.result }}',
            'ANY' => '${{ needs.plan.outputs.any }}', 'VALIDATE' => '${{ needs.validate.result }}' }
assert_policy(required['needs'].sort == %w[plan policy validate] && required['if'] == 'always()' &&
              required['name'] == "${{ github.event_name == 'workflow_dispatch' && 'Manual CI result' || 'CI required' }}" &&
              required['steps'].size == 1 && required['steps'].first['env'] == results &&
              !jobs.fetch('policy').key?('if') && !jobs.fetch('plan').key?('if') &&
              jobs.fetch('plan')['outputs']['any'] == '${{ steps.select.outputs.any }}' &&
              jobs.fetch('validate')['if'] == "needs.plan.outputs.any == 'true'" &&
              jobs['validate'].dig('strategy', 'matrix') == '${{ fromJSON(needs.plan.outputs.matrix) }}' &&
              jobs['validate']['steps'].any? { |s| s['uses'] == './.github/actions/validate' },
              'incomplete required check')
assert_policy(jobs.values.none? { |j| j['permissions'] || j['environment'] || j['continue-on-error'] }, 'CI overrides')
checks = jobs['policy']['steps'].map { |s| s['run'] }.compact.join("\n")
assert_policy(['actionlint', 'ruby .github/scripts/policy.rb', 'node --test', 'build-tools.sh',
               'RUSTHOST_RELEASE_REHEARSAL=1 cargo test', 'run.mjs ci'].all? { |s| checks.include?(s) },
              'missing release validation')
assert_policy(validate.map { |s| s['run'] }.compact.join("\n").then { |commands|
  commands.include?('cargo fmt -p "$PACKAGE" --check') &&
    commands.include?('cargo check --locked -p "$PACKAGE" --all-targets') &&
    commands.include?('cargo clippy --locked -p "$PACKAGE" --all-targets --all-features') &&
    commands.include?('cargo test --locked -p "$PACKAGE" --all-features')
}, 'missing plugin validation')
caches = validate.select { |step| step['uses']&.start_with?('actions/cache@') }
cache = caches.first
assert_policy(caches.size == 1 && cache['if'] == "inputs.cache-key != ''" &&
              cache['with'].keys.sort == %w[key path] && cache['with']['path'] == '~/.cargo/registry/cache' &&
              %w[inputs.package inputs.target inputs.cache-key rust-toolchain.toml].all? { |k| cache['with']['key'].include?(k) },
              'cache too broad')

jobs = release.fetch('jobs')
assert_policy(release['concurrency'] == { 'group' => 'official-plugin-catalogue', 'cancel-in-progress' => false },
              'publications must be serialized')
assert_policy(jobs['native']['steps'].any? { |step|
  step['run']&.include?('cargo build --locked --release -p "$PACKAGE" --message-format=json-render-diagnostics')
}, 'missing locked native release build')
assert_policy(jobs.keys.sort == %w[build catalogue check native prepare publish sign verify], 'release job set')
assert_policy(jobs['publish'].dig('outputs', 'publication') == '${{ steps.publish.outputs.publication }}' &&
              jobs['publish']['steps'].any? { |s| s['id'] == 'publish' &&
                s.dig('env', 'TOOL_DIGESTS') == '${{ needs.prepare.outputs.digests }}' } &&
              jobs['catalogue']['steps'].any? { |s| s.dig('env', 'PUBLICATION') == '${{ needs.publish.outputs.publication }}' },
              'unbound published release identity')
native = jobs['build']['steps'].find { |s| s.dig('with', 'pattern') }
assert_policy(jobs['prepare'].dig('outputs', 'single') == '${{ steps.plan.outputs.single }}' && native &&
              native.dig('with', 'name') == '${{ needs.prepare.outputs.single }}' &&
              native.dig('with', 'pattern') == 'native-${{ github.run_id }}-${{ github.run_attempt }}-*' &&
              native.dig('with', 'path') == '${{ runner.temp }}/inputs/${{ needs.prepare.outputs.single }}',
              'wrong single or multi-target download layout')
events = release['on'] || release[true]
assert_policy(events.keys.sort == %w[push workflow_dispatch] && events['push'] == { 'tags' => ['rusthost-*-v[0-9]*'] },
              'release trigger')
assert_policy(!release.fetch('env').to_s.match?(secret), 'workflow secrets')
environments = { 'sign' => 'release-signing', 'publish' => 'release', 'catalogue' => 'release-signing' }
official = "github.repository == 'csd113/RustHost-Plugins' && github.ref_type == 'tag' && " \
           "github.ref_protected && github.actor == 'csd113' && github.triggering_actor == 'csd113' && " \
           "vars.APPROVED_RELEASE_SHA == github.sha && vars.OFFICIAL_KEY_SHA256 != ''"
jobs.each do |name, job|
  protected_job = environments.key?(name)
  permissions = protected_job ? { 'actions' => 'read', 'contents' => name == 'publish' ? 'write' : 'read' } : readonly
  assert_policy(job.fetch('permissions', readonly) == permissions && job['environment'] == environments[name], 'wrong permissions or environment')
  assert_policy(!job['continue-on-error'] && !job.to_s.match?(/cache-key|actions\/cache@|pull_request_target/), 'unsafe release build')
  assert_policy(!job.fetch('env', {}).to_s.match?(secret), 'job-wide signing key')
  if protected_job
    assert_policy(job['runs-on'] == 'ubuntu-24.04' && job['if'] == official &&
                  job['steps'].none? { |s| s['uses'] == './.github/actions/validate' },
                  'unprotected deployment')
  else
    assert_policy(!job.key?('if'), 'skippable build or verification')
  end
  signers = job.fetch('steps').select { |step| step.to_s.match?(secret) }
  assert_policy(signers.size == (%w[sign catalogue].include?(name) ? 1 : 0), 'wrong signing step count')
  signers.each do |step|
    assert_policy(step.fetch('run').start_with?("node .github/scripts/release/run.mjs #{name}") &&
                  step.fetch('env') == { 'MINISIGN_KEY' => '${{ secrets.MINISIGN_KEY }}',
                                         'MINISIGN_PASSWORD' => '${{ secrets.MINISIGN_PASSWORD }}' },
                  'secret outside isolated signing step')
  end
end

{ 'sign' => %w[approve-sign sign], 'publish' => %w[publish], 'catalogue' => %w[readback catalogue] }.each do |name, commands|
  runs = jobs[name]['steps'].map { |step| step['run'] }.compact
  assert_policy(runs.map { |run| run[/\Anode \.github\/scripts\/release\/run\.mjs ([a-z-]+)(?: >>"\$GITHUB_OUTPUT")?\z/, 1] } == commands,
                'unexpected commands in privileged jobs')
end
%w[prepare native build check sign verify publish catalogue].each_cons(2) do |before, after|
  assert_policy(Array(jobs[after]['needs']).include?(before), "missing dependency on #{before}")
end
