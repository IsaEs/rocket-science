import datetime as dt
import unittest
import tempfile
import subprocess
from pathlib import Path
from unittest.mock import patch
import json
import io
import zipfile
import hashlib
from ci_release_evidence import COMPONENTS, FULL_STEPS, TED_RUST_STEPS, same_inputs, select, full_job, select_pr, select_main, git_paths, proof_artifact

NOW=dt.datetime(2027,1,1,tzinfo=dt.timezone.utc)
REPO='example/project'
OLD='a'*40
NEW='b'*40

def run(**changes):
    return dict(id=123,event='push',head_branch='main',head_repository={'full_name':REPO},head_sha=OLD,created_at=NOW.isoformat(),status='completed',conclusion='success') | changes

def jobs(component):
    j=[dict(name='radar + ted (windows-x86_64)' if component=='paired' else f'{component} (windows-x86_64)',status='completed',conclusion='success',steps=[dict(name=n,conclusion='success') for n in FULL_STEPS[component]])]
    if component=='ted':
        j.append(dict(name='ted Rust full tests (windows-x86_64)',status='completed',conclusion='success',steps=[dict(name=n,conclusion='success') for n in TED_RUST_STEPS]))
        j.append(dict(name='ted voice model (windows-x86_64)',status='completed',conclusion='success',steps=[dict(name='Install the model, recognise synthetic Turkish speech, remove it',conclusion='success')]))
    return j

class Evidence(unittest.TestCase):
    def choose(self, component='radar',runs=None,paths=None,job_list=None):
        return select(component,REPO,NEW,[run()] if runs is None else runs,lambda _: jobs(component) if job_list is None else job_list,lambda a,b: [] if paths is None else paths,NOW)
    def test_unchanged_components(self):
        for component in COMPONENTS:
            self.assertEqual(self.choose(component), '123')
            for other in COMPONENTS:
                self.assertEqual(self.choose(component,paths=[other+'/src/main.rs']), None if component==other or (component=='ted' and other=='radar') else '123')
    def test_ted_feature_proof_requires_actual_new_checks(self):
        for path in ('radar/src/configured_read.rs', 'radar/src/read_control.rs', 'radar/Cargo.toml',
                     'ted/src/radar_bridge/direct_read.rs', '.github/workflows/ted.yml'):
            self.assertFalse(same_inputs('ted',[path]))
            self.assertIsNone(self.choose('ted',paths=[path]))
        r = run(event='pull_request', head_branch='feature', run_attempt=1)
        tree = 'c'*40
        j = jobs('ted')
        j.append(dict(name='Full PR source proof (ted)',status='completed',conclusion='success',
                      steps=[dict(name='Record actual tested merge tree',conclusion='success')]))
        proof = dict(version=1,component='ted',repository=REPO,head=OLD,checkout='d'*40,
                     tree=tree,run=123,attempt=1)
        def pick():
            return select_pr('ted',REPO,NEW,tree,[r],lambda _: j,lambda *_: proof,lambda *_: [],NOW)
        self.assertEqual(self.choose('ted',job_list=j),'123')
        self.assertEqual(pick(),'123')
        rust_job = next(job for job in j if job['name']=='ted Rust full tests (windows-x86_64)')
        for name in ('Direct Radar feature lint', 'Direct Radar worker tests', 'Direct Radar CLI tests', 'Persistent read fixture library tests', 'Persistent read fixture process tests'):
            step = next(step for step in rust_job['steps'] if step['name']==name)
            step['conclusion']='skipped'
            self.assertIsNone(self.choose('ted',job_list=j))
            self.assertIsNone(pick())
            rust_job['steps'].remove(step)
            self.assertIsNone(self.choose('ted',job_list=j))
            self.assertIsNone(pick())
            step['conclusion']='success'
            rust_job['steps'].append(step)

    def test_paired_dependencies(self):
        self.assertEqual(self.choose('paired',paths=['pist/src/main.rs']), '123')
        for path in ('radar/src/main.rs','ted/src/main.rs','Cargo.lock'):
            self.assertIsNone(self.choose('paired',paths=[path]))
    def test_shared_unknown_changes(self):
        for path in ('Cargo.lock','Cargo.toml','.github/workflows/ted.yml','.cargo/config.toml','future/src/lib.rs','README.md','ted'):
            for component in COMPONENTS: self.assertIsNone(self.choose(component,paths=[path]))
    def test_radar_core_shared_paths_require_fresh_proof(self):
        for path in ('radar-core/src/lib.rs','radar-core/src/jira.rs','radar-core/Cargo.toml','radar-core/tests/parity.rs'):
            for component in (*COMPONENTS, 'paired'):
                self.assertFalse(same_inputs(component,[path]))
                self.assertIsNone(self.choose(component,paths=[path]))
    def test_legacy_radar_proof_without_core_checks_is_rejected(self):
        # Old successful jobs that had no core steps cannot authorize a tagged
        # build even when the selector is given an otherwise exact candidate.
        core_steps={'Radar core formatting','Radar core lint','Radar core tests'}
        j=jobs('radar')
        j[0]['steps']=[step for step in j[0]['steps'] if step['name'] not in core_steps]
        self.assertFalse(full_job(j,'radar'))
        self.assertIsNone(self.choose('radar',job_list=j))
        r=run(event='pull_request',head_branch='feature',run_attempt=1)
        tree='c'*40
        j.append(dict(name='Full PR source proof (radar)',status='completed',conclusion='success',steps=[dict(name='Record actual tested merge tree',conclusion='success')]))
        proof=dict(version=1,component='radar',repository=REPO,head=OLD,checkout='d'*40,tree=tree,run=123,attempt=1)
        def pick():
            return select_pr('radar',REPO,NEW,tree,[r],lambda _: j,lambda *_: proof,lambda *_: [],NOW)
        self.assertIsNone(pick())
        for name in core_steps:
            j[0]['steps'].append(dict(name=name,conclusion='success'))
        self.assertEqual(pick(),'123')
        for name in core_steps:
            action=next(step for step in j[0]['steps'] if step['name']==name)
            action['conclusion']='skipped'
            self.assertIsNone(pick())
            action['conclusion']='success'
    def test_radar_configured_read_changes_require_fresh_proof(self):
        for path in ('radar/src/lib.rs', 'radar/src/configured_read.rs', 'radar/Cargo.toml',
                     '.github/workflows/radar.yml', '.github/scripts/ci_release_evidence.py'):
            for component in ('radar', 'paired'):
                self.assertFalse(same_inputs(component, [path]))
                self.assertIsNone(self.choose(component, paths=[path]))

    def test_radar_feature_on_checks_required_in_main_and_ready_pr_proof(self):
        feature_steps = {'Radar configured read lint', 'Radar configured read library tests'}
        r = run(event='pull_request', head_branch='feature', run_attempt=1)
        tree = 'c' * 40
        proof = dict(version=1, component='radar', repository=REPO, head=OLD,
                     checkout='d' * 40, tree=tree, run=123, attempt=1)
        j = jobs('radar')
        j.append(dict(name='Full PR source proof (radar)', status='completed',
                      conclusion='success', steps=[dict(name='Record actual tested merge tree',
                                                        conclusion='success')]))

        def pick():
            return select_pr('radar', REPO, NEW, tree, [r], lambda _: j,
                             lambda *_: proof, lambda *_: [], NOW)

        self.assertEqual(self.choose('radar', job_list=j), '123')
        self.assertEqual(pick(), '123')
        for name in feature_steps:
            step = next(s for s in j[0]['steps'] if s['name'] == name)
            step['conclusion'] = 'skipped'
            self.assertIsNone(self.choose('radar', job_list=j))
            self.assertIsNone(pick())
            j[0]['steps'].remove(step)
            self.assertIsNone(self.choose('radar', job_list=j))
            self.assertIsNone(pick())
            step['conclusion'] = 'success'
            j[0]['steps'].append(step)

    def test_no_untrusted_or_incomplete(self):
        for change in ({'event':'pull_request'},{'head_branch':'feature'},{'head_repository':{'full_name':'other/project'}},{'status':'in_progress'},{'conclusion':'failure'},{'created_at':(NOW-dt.timedelta(hours=25)).isoformat()},{'head_sha':'bad'}):
            self.assertIsNone(self.choose(runs=[run(**change)]))
    def test_newer_matching_red_blocks_old_green(self):
        self.assertIsNone(self.choose(runs=[run(id=124,status='completed',conclusion='failure'),run()]))
    def test_missing_and_skipped_steps_are_not_proof(self):
        for component in COMPONENTS:
            for step in FULL_STEPS[component]:
                j=jobs(component)
                next(s for s in j[0]['steps'] if s['name']==step)['conclusion']='skipped'
                self.assertIsNone(self.choose(component,job_list=j))
        self.assertFalse(full_job(jobs('ted')[:1],'ted'))
    def test_ready_pr_exact_tree_proof(self):
        r=run(event='pull_request',head_branch='feature',run_attempt=1)
        tree='c'*40
        j=jobs('ted')+[dict(name='Full PR source proof (ted)',status='completed',conclusion='success',steps=[dict(name='Record actual tested merge tree',conclusion='success')])]
        proof=dict(version=1,component='ted',repository=REPO,head=OLD,checkout='d'*40,tree=tree,run=123,attempt=1)
        def pick(p=proof,rr=r,jj=j):
            return select_pr('ted',REPO,NEW,tree,[rr],lambda _: jj,lambda *_: p,lambda *_: [],NOW)
        self.assertEqual(pick(),'123')
        for changed in ({'tree':'e'*40},{'head':'e'*40},{'run':124},{'attempt':2},{'repository':'other/project'},{'checkout':'bad'}):
            self.assertIsNone(pick(p=proof|changed))
        self.assertIsNone(pick(rr=r|{'head_repository':{'full_name':'other/project'}}))
        self.assertIsNone(pick(jj=j[:-1]))
        self.assertIsNone(pick(p=None))
    def test_matching_main_failure_vetoes_pr_reuse(self):
        self.assertEqual(select_main('ted',REPO,NEW,[run(conclusion='failure')],lambda _: jobs('ted'),lambda *_: [],NOW),(None,True))
        self.assertEqual(select_main('ted',REPO,NEW,[run(status='in_progress')],lambda _: jobs('ted'),lambda *_: [],NOW),(None,False))
    def test_rename_across_components_invalidates_both(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                return subprocess.check_output(['git','-C',tmp,*args],text=True).strip()
            git('init','-q');git('config','user.email','fixture@example.invalid');git('config','user.name','fixture')
            root=Path(tmp);(root/'ted').mkdir();(root/'radar').mkdir();(root/'ted'/'test.txt').write_text('fixture')
            git('add','.');git('commit','-qm','old');old=git('rev-parse','HEAD');git('mv','ted/test.txt','radar/test.txt');git('commit','-qm','new');new=git('rev-parse','HEAD')
            import os
            cwd=os.getcwd()
            try:
                os.chdir(tmp);paths=git_paths(old,new)
            finally:
                os.chdir(cwd)
            self.assertEqual(set(paths),{'ted/test.txt','radar/test.txt'})
            self.assertFalse(same_inputs('ted',paths));self.assertFalse(same_inputs('radar',paths));self.assertTrue(same_inputs('pist',paths))
    def test_artifact_digest_and_bounded_archive(self):
        buf=io.BytesIO()
        with zipfile.ZipFile(buf,'w') as z: z.writestr('proof.json',json.dumps({'version':1}))
        raw=buf.getvalue();asset={'id':10,'name':'ci-source-proof-ted','expired':False,'size_in_bytes':len(raw),'digest':'sha256:'+hashlib.sha256(raw).hexdigest()}
        with patch('ci_release_evidence.api',return_value={'artifacts':[asset]}),patch('ci_release_evidence.subprocess.check_output',return_value=raw):
            self.assertEqual(proof_artifact(REPO,run(),'ted'),{'version':1})
        for changed in ({'digest':'sha256:bad'},{'size_in_bytes':999999},{'expired':True}):
            with patch('ci_release_evidence.api',return_value={'artifacts':[asset|changed]}),patch('ci_release_evidence.subprocess.check_output',return_value=raw):
                self.assertIsNone(proof_artifact(REPO,run(),'ted'))
    def test_workflow_wires_full_gates_and_safe_release(self):
        workflow=Path(__file__).resolve().parents[1]/'workflows'
        for component in ('ted','radar','pist','paired'):
            source=(workflow/f'{component}.yml').read_text()
            self.assertIn('ready_for_review',source)
            self.assertIn(f'ci-source-proof-{component}',source)
            self.assertIn(f'CI_COMPONENT: {component}',source)
            self.assertIn('github.event_name == \'pull_request\' && !github.event.pull_request.draft',source)
        for component in ('radar','ted','paired'):
            source=(workflow/f'{component}.yml').read_text()
            self.assertEqual(source.count('      - "radar-core/**"'),2)
        radar=(workflow/'radar.yml').read_text()
        self.assertIn('needs: [windows]',radar)
        self.assertEqual(radar.count('      - "radar/**"'), 2)
        feature_test = radar.split('      - name: Radar configured read library tests\n', 1)[1].split('      - name:', 1)[0]
        self.assertIn("if: ${{ (github.event_name != 'pull_request' || !github.event.pull_request.draft) && !(inputs.release_tag != '' && inputs.reuse_full_tests) }}", feature_test)
        self.assertIn('run: cargo test -p radar --locked\n', radar)

        for step, command in (
            ('Radar configured read lint', 'cargo clippy -p radar --all-targets --locked --features configured-read -- -D warnings'),
            ('Radar configured read library tests', 'cargo test -p radar --locked --features configured-read --lib'),
            ('Radar core formatting', 'cargo fmt -p radar-core -- --check'),
            ('Radar core lint', 'cargo clippy -p radar-core --all-targets --locked -- -D warnings'),
            ('Radar core tests', 'cargo test -p radar-core --locked'),
        ):
            self.assertIn('name: '+step,radar)
            self.assertIn('run: '+command,radar)
            self.assertIn(step,FULL_STEPS['radar'])
        ted=(workflow/'ted.yml').read_text()
        self.assertIn('needs: [windows, rust-tests, voice-model]',ted)
        self.assertIn('name: ted Rust full tests (windows-x86_64)',ted)
        self.assertEqual(ted.count('      - "radar/**"'),2)
        for step, command in (
            ('Direct Radar feature lint','cargo clippy -p ted --all-targets --locked --features direct-radar-read -- -D warnings'),
            ('Direct Radar worker tests','cargo test -p ted --locked --features direct-radar-read --lib radar_bridge::direct_read'),
            ('Direct Radar CLI tests','cargo test -p ted --locked --features direct-radar-read --test direct_radar_cli'),
            ('Persistent read fixture library tests','cargo test -p ted --locked --features direct-radar-read --lib persistent_read_fixture'),
            ('Persistent read fixture process tests','cargo test -p ted --locked --features direct-radar-read --test persistent_read_fixture'),
        ):
            self.assertIn('name: '+step,ted)
            self.assertIn('run: '+command,ted)
            self.assertIn(step,TED_RUST_STEPS)
        self.assertIn('run: cargo build -p ted --profile release --locked\n',ted)
        self.assertIn('run: cargo test -p ted --locked\n',ted)
        release=(workflow/'release.yml').read_text()
        self.assertIn("needs: [validate, radar, ted, pist, paired]",release)
        self.assertIn("needs.paired.result == 'skipped' && needs.validate.outputs.reuse_paired == 'true'",release)
        self.assertIn('Check startup and embedded release tag',release)
        self.assertIn('sha256sum --strict --check SHA256SUMS',release)
    def test_release_draft_status_guard(self):
        release=(Path(__file__).resolve().parents[1]/'workflows'/'release.yml').read_text()
        draft=release.split('\n  draft:\n',1)[1]
        self.assertIn('    needs: smoke\n',draft)
        expressions=[line.strip()[len('if: ${{ '):-len(' }}')] for line in draft.splitlines()
                     if line.startswith('    if: ${{ ') and line.endswith(' }}')]
        # Assert the actual job-level guard, including a status function. Without
        # it Actions adds success() and a transitive skipped job can suppress draft.
        self.assertEqual(expressions,["!cancelled() && needs.smoke.result == 'success'"])
        cases=(
            ('full checks',False,'success',True),
            ('verified paired reuse (transitive skip)',False,'success',True),
            ('failed smoke',False,'failure',False),
            ('skipped smoke',False,'skipped',False),
            ('cancelled smoke',False,'cancelled',False),
            ('workflow cancellation despite successful smoke',True,'success',False),
        )
        for label,cancelled,smoke,allowed in cases:
            with self.subTest(label=label):
                values={"!cancelled()":not cancelled,"needs.smoke.result == 'success'":smoke=='success'}
                self.assertEqual(all(values[clause] for clause in expressions[0].split(' && ')),allowed)
    def test_draft_job_cannot_authorize(self):
        j=jobs('ted');j[0]['name']='ted fast (draft)'
        self.assertIsNone(self.choose('ted',job_list=j))

if __name__=='__main__': unittest.main()
