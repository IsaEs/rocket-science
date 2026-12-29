"""Optional real paired TED/Radar smoke, loopback-only; no remote writes.

Run with both freshly built binaries:
  python ted/tests/worklog_paired_smoke.py --ted ted/target/debug/ted --radar radar/target/debug/radar
"""
import argparse
import json
import hashlib
import tempfile
import subprocess
import os
import threading
from pathlib import Path
from http.server import ThreadingHTTPServer,BaseHTTPRequestHandler
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--ted', type=Path, required=True)
parser.add_argument('--radar', type=Path, required=True)
args = parser.parse_args()
TED = args.ted.resolve(strict=True)
RADAR = args.radar.resolve(strict=True)
assert TED.is_file() and RADAR.is_file()
seen=[]
D='2026-12-15'
def compact(v): return json.dumps(v,ensure_ascii=False,separators=(',',':'))
def digest(v):return hashlib.sha256(compact(v).encode()).hexdigest()
class H(BaseHTTPRequestHandler):
 def log_message(self,*args):pass
 def out(self,value,status=200):
  b=compact(value).encode();self.send_response(status); self.send_header('Content-Type','application/json'); self.send_header('Content-Length',str(len(b))); self.end_headers(); self.wfile.write(b)
 def do_GET(self):
  seen.append(('GET',self.path))
  if self.path=='/rest/api/2/myself': self.out({'key':'fixture'})
  elif self.path=='/rest/api/2/issue/DEMO-1?fields=summary': self.out({'key':'DEMO-1','id':'10'})
  elif self.path=='/rest/api/2/issue/DEMO-2?fields=summary': self.out({'key':'DEMO-2','id':'11'})
  elif self.path=='/rest/api/2/issue/10/worklog/42':self.out({'id':'42','issueId':'10','author':{'key':'fixture'},'started':D+'T09:00:00.000+0000','timeSpentSeconds':3600,'comment':'synthetic'})
  elif self.path=='/rest/tempo-timesheets/4/worklogs/43': self.out(tempo_row)
  else:self.out({},404)
 def do_POST(self):
  seen.append(('POST',self.path))
  data=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
  if self.path=='/rest/tempo-timesheets/4/worklogs/search' and data=={'from':D,'to':D,'worker':['fixture'],'taskKey':['DEMO-2']}:self.out([tempo_row])
  else:self.out({},403)
tempo_row={'tempoWorklogId':43,'worker':'fixture','issue':{'key':'DEMO-2','id':'11'},'started':D+'T09:00:00.000','timeSpentSeconds':3600,'comment':'synthetic\n\n[ted:'+D+':DEMO-2]','attributes':{}}
server=ThreadingHTTPServer(('127.0.0.1',0),H)
threading.Thread(target=server.serve_forever,daemon=True).start()
try:
 with tempfile.TemporaryDirectory() as tmp:
  p=Path(tmp).resolve();site='http://127.0.0.1:'+str(server.server_port)
  (p/'settings.json').write_text(compact({'active_profile':'fixture','profiles':{'fixture':{'jira':{'url':site,'token':'synthetic'}}},'network':{'accept_invalid_certs':False,'bypass_proxy':True,'timeout_seconds':3},'cache':{'enabled':False}}))
  config=p/'ted.toml'
  config.write_text('version=1\n[radar]\nexecutable='+compact(str(RADAR))+'\nno_daemon=true\n[daemon]\nstate_dir="state"\n[worklog]\nbackend="jira"\nauto_send=false\nnotify=false\n[workflows]\ndirectory="workflows"\nrunner=false\n[deploy]\nenabled=false\n[jenkins]\nenabled=false\n[pr_gate]\nenabled=false\n[update]\nenabled=false\n')
  f=p/'state'/'worklog'/(D+'.json');f.parent.mkdir(parents=True)
  entries=[]
  for key,backend in [('DEMO-1','jira'),('DEMO-2','tempo')]:
   payload={'backend':backend,'context':{'profile':'fixture','site':site+'/rest/api/2','actor':'fixture'},'issue':key,'date':D,'start':'09:00','utc_offset':'+00:00' if backend=='jira' else '', 'minutes':60,'comment':'synthetic','attributes':[],'marker':'[ted:'+D+':'+key+']' if backend=='tempo' else ''}
   entries.append({'key':key,'minutes':60,'comment':'synthetic','status':'uncertain','receipt':{'payload':payload,'token':digest(payload),'outcome':'attempted','id':None}})
  draft={'date':D,'prepared_at':'','target_minutes':120,'already_logged_minutes':0,'entries':entries}
  f.write_text(compact(draft));before=f.read_bytes()
  def ted(*args):
   r=subprocess.run([str(TED),'worklog','--config',str(config),'--cwd',str(p),*args,'--date',D],cwd=p,env={**{k:v for k,v in os.environ.items() if not k.startswith(('RADAR_','TED_'))},'RADAR_SETTINGS_PATH':str(p/'settings.json')},capture_output=True,text=True,timeout=35)
   assert r.returncode==0,r.stderr
   return json.loads(r.stdout)
  rev=ted('inventory')['revision']
  for k,backend,id in [('DEMO-1','jira','42'),('DEMO-2','tempo','43')]:
   v=ted('reconcile-preview','--issue',k,'--revision',rev,*(['--jira-id',id] if backend=='jira' else []))
   assert v['outcome']=='positive' and v['receipt_id']==id and v['retry_allowed']==False and v['apply_available']==False and v['full_day_blocked']==True,v
   print(backend,'real paired TED->Radar positive proof; local not applied')
  assert f.read_bytes()==before
  assert len(seen)>=10 and all(method=='GET' or (method=='POST' and path=='/rest/tempo-timesheets/4/worklogs/search') for method,path in seen),seen
  print('PASS',len(seen),'audited local requests, zero mutation endpoints; draft byte-identical')
finally:server.shutdown()
