import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';

const windows = process.platform === 'win32';
const ext = windows ? '.exe' : '';
const [platform, target, clientSHA, pluginSHA] = process.argv.slice(2);
const engine = resolve('engine', 'target', 'debug', 'rusthost-engine' + ext);
const scratch = join(homedir(), 'Downloads/GitHub/codex-scratch/RustHost-Plugins');
mkdirSync(scratch, { recursive: true, mode: 0o700 });
const root = mkdtempSync(join(scratch, 'Live9-'));
const data = join(root, 'data');
const page = '<!doctype html><title>Static acceptance</title><p>RustHost Arti 0.1.2</p>\n';
const env = { ...process.env, TMPDIR: root, TEMP: root, TMP: root };
const options = { cwd: root, env, windowsHide: true };
const sha = path => createHash('sha256').update(readFileSync(path)).digest('hex');
let mounted = false;
const volume = join(root,'client-volume');
let stage = 'check native engine', host, client, enabled = false;
function check(ok) { if (!ok) throw Error(stage); }
// Keep runner output independent of addresses, private paths and credentials.
function installationSummary(raw) {
  const phases = [
    'Downloading the catalogue of official', 'Checking packages',
    'Downloading rusthost-arti 0.1.2', 'Checking rusthost-arti 0.1.2',
    'Install Tor onion service 0.1.2', 'Installing rusthost-arti 0.1.2',
    'Testing rusthost-arti at startup',
  ];
  const codes = [
    'source-failed','not-found','package-invalid','not-trusted','dependency',
    'conflict','settings-invalid','invalid-arguments','not-approved','not-installed',
    'incompatible','unavailable','limit-exceeded','timed-out','plugin-crashed','internal',
  ];
  const reasons = [
    'no certificate authorities','no answer in time','invalid peer certificate',
    'cannot connect','the request failed','the download stopped','no stable official',
    'could not be saved','expected an immutable','does not match its catalogue',
    'broken redirect','permission denied','no such file','file name too long',
    'read-only file system','access is denied','invalid data','no space left',
    'control socket','does not answer','not compatible','no compatible',
    'could not be started','unexpected github api','does not match its catalogue',
    'nothing was installed','timed out','unexpected answer','does not support',
    'closed the connection','is not installed','returned an error','invalid response',
    'could not be read','the file is larger','requires rusthost','failed to start','at startup','not a valid','too long','has no access',
  ];
  const message = raw.split('error: ').at(-1).toLowerCase();
  const phase = phases.findLast(item => raw.includes(item)) ?? 'before progress';
  const code = codes.find(item => message.includes('['+item+']')) ?? 'other';
  const reason = reasons.find(item => message.includes(item)) ?? 'unclassified';
  const http = message.match(/\b(api\.github\.com|github\.com|release-assets\.githubusercontent\.com) answered ([45]\d\d)\b/);
  return {phase,code,reason,http:http ? http[1]+' '+http[2] : 'none'};
}
function exec(file, args, input, timeout = 120000) {
  const cmd = spawnSync(file, args, { ...options, encoding: 'utf8', input, timeout });
  if (file === engine && args.includes('install')) {
    console.log('Offline installer', installationSummary(cmd.stderr + '\n' + cmd.stdout));
  }
  if (cmd.status !== 0) {
    console.log('Command failed at',stage,'exit',cmd.status,'signal',cmd.signal);
    throw Error(stage);
  }
  return cmd.stdout.replaceAll('\r\n', '\n');
}
function cli(...args) { return exec(engine, ['--data-dir',data,...args]); }
function launch(file,args,extra = {}) {
  const child = spawn(file,args,{...options, ...extra,stdio:'ignore'});
  child.on('error', () => { process.exitCode = 1; });
  return child;
}
async function stop(child) {
  if (!child?.pid || child.exitCode !== null || child.signalCode) return;
  child.kill(windows ? 'SIGTERM' : 'SIGINT');
  for (let i=0; i<60 && child.exitCode === null && !child.signalCode; ++i) await sleep(100);
  if (child.exitCode === null && !child.signalCode) child.kill('SIGKILL');
}
const curl = windows ? 'curl.exe' : 'curl';
const local = (port, path) => exec(curl, ['-q','--noproxy','*','-s','--max-time','6','-w','%{http_code}','http://127.0.0.1:'+port+path]);
function localProof() {
  check(local(37241,'/') === page+'200');
  check(local(37241,'/api/status').endsWith('404'));
  check(local(37242,'/api/status').endsWith('401'));
}
try {
  check(process.arch === 'x64' && process.env.RUNNER_ARCH === 'X64');
  const version = exec(engine,['--version']);
  check(version.includes('RustHost 2.0.0-alpha.1') && version.includes('Commit: ef4f337b83fe') && version.includes('Target: '+target));
  console.log(target,'engine ef4f337 confirmed');
  stage = 'verify Tor Project client';
  const bundle = platform === 'macos' ? 'tor-browser-macos-16.0.4.dmg' : 'tor-expert-bundle-'+platform+'-x86_64-16.0.4.tar.gz';
  exec(curl, ['-q','-fsSL','--proto','=https','--proto-redir','=https','--max-time','90','--output',bundle,'https://dist.torproject.org/torbrowser/16.0.4/'+bundle]);
  check(sha(join(root,bundle)) === clientSHA);
  stage = 'prepare verified Tor client';
  let torFolder = join(root,'tor');
  if(platform === 'macos'){
    mkdirSync(volume);
    exec('hdiutil',['attach','-readonly','-nobrowse','-mountpoint',volume,join(root,bundle)]);
    mounted = true;
    torFolder=join(volume,'Tor Browser.app','Contents','MacOS','Tor');
    exec('codesign',['--verify',join(torFolder,'tor')]);
  } else {
    exec('tar',['-xzf',bundle,'tor/']);
  }
  const tor = join(torFolder,'tor'+ext);
  const config = join(root,'torrc');
  writeFileSync(config,'');
  stage = 'start isolated Tor client';
  const torenv = platform === 'linux' ? {...env,LD_LIBRARY_PATH:torFolder} : env;
  client = launch(tor,['-f',config,'--defaults-torrc',config,'--DataDirectory',join(root,'independent'),'--SocksPort','127.0.0.1:37243','--ClientOnly','1','--Log','notice stdout'],{env:torenv,cwd:torFolder});
  await sleep(1500);
  check(client.pid && client.exitCode===null && !client.signalCode);
  stage = 'start loopback site';
  mkdirSync(join(data,'site'),{ recursive:true });
  writeFileSync(join(data,'site','index.html'),page);
  writeFileSync(join(data,'settings.toml'),'[server]\nbind="127.0.0.1"\nport=37241\nauto_port_fallback=false\nopen_browser_on_start=false\n[admin]\nbind="127.0.0.1"\nport=37242\n[site]\n[logging]\n[console]\n[identity]\n');
  host = launch(engine,['--data-dir',data,'--headless']);
  for(let i=0;i<30;i++) {
    await sleep(500);
    check(host.exitCode===null);
    try { if (local(37241,'/ready').endsWith('200')) break; } catch { /* startup */ }
  }
  localProof();
  stage = 'inspect independently attested offline package';
  check(platform === 'linux' && target === 'x86_64-unknown-linux-gnu');
  const file = join(process.env.LIVE9_PACKAGE_DIR,'rusthost-arti-0.1.2-x86_64-unknown-linux-gnu.rhp');
  check(sha(file) === 'b2392c8f85affea2d6477db62a01a132b71a78d32614d72fcfef10674fa95c95');
  const report = cli('package','inspect',file);
  check(report.includes('Tor onion service 0.1.2 (rusthost-arti)'));
  check(report.includes('x86_64-unknown-linux-gnu') && report.includes('Host service site-ingress'));
  check(report.includes('7bbf2c26cb349a16c745fd6dec90a6d783887faca9c28d64913b08e7cc331ca1'));
  console.log('Verified release package passed inspection for Linux x86-64');
  stage = 'explicit offline installation';
  cli('plugin','install',file,'--no-enable','--trust-unverified','--yes');
  stage = 'match installed binary';
  const installed = join(data,'plugins','rusthost-arti','package','bin','rusthost-arti'+ext);
  check(sha(installed) === pluginSHA);
  check(cli('plugin','show','rusthost-arti').includes('Tor onion service 0.1.2 (rusthost-arti)'));
  console.log('Arti 0.1.2 offline executable SHA-256 matched',pluginSHA);
  stage = 'enable Arti';
  cli('plugin','enable','rusthost-arti');
  enabled = true;
  let onion;
  stage = 'wait for publication';
  for(let i=0;i<90;i++){
    check(host.exitCode===null && !host.signalCode && client.exitCode===null && !client.signalCode);
    const status=cli('tor','status');
    if(status.startsWith('Tor hosting: published\n')){
      check(status.includes('rusthost-arti 0.1.2, enabled'));
      onion = status.match(/^Address:\s+(http:\/\/[a-z2-7]{56}\.onion)$/m)?.[1];
      break;
    }
    await sleep(4000);
  }
  check(onion);
  check(client.exitCode===null && !client.signalCode);
  console.log('Published, checking through the independent client');
  function visit(path) {
    return exec(curl,['-q','-s','--max-time','45','--socks5-hostname','127.0.0.1:37243','--noproxy','','-w','%{http_code}','--config','-'],'url = "'+onion+path+'"\n',52000);
  }
  stage = 'independent onion fetch';
  let result;
  for(let i=0;i<4;i++){
    check(client.exitCode===null && !client.signalCode);
    try {
      result=visit('/');
      const status=result.slice(-3);
      console.log('Onion HTTP result', /^\d{3}$/.test(status) ? status : 'invalid', 'bytes', Buffer.byteLength(result)-3);
      if (!['502','503','504'].includes(status)) break;
    } catch { console.log('Connection not ready'); }
    await sleep(8000);
  }
  check(result===page+'200');
  console.log('HTTP and Tor 200 exact static bytes',Buffer.byteLength(page));
  stage = 'admin isolation';
  check(visit('/api/status').endsWith('404'));
  localProof();
  console.log('Onion and HTTP status route 404, local signed-out admin 401');
  stage = 'disable and confirm HTTP';
  cli('plugin','disable','rusthost-arti','--yes');
  enabled=false;
  check(cli('tor','status').includes('plugin is disabled'));
  localProof();
  console.log('Arti disabled, HTTP and local administration intact');
} catch {
  console.error('Native acceptance failed at',stage);
  process.exitCode=1;
} finally {
  if(enabled)try { cli('plugin','disable','rusthost-arti','--yes'); } catch { process.exitCode=1; }
  await stop(client);
  await stop(host);
  if(mounted) {
    try { exec('hdiutil',['detach',volume]); mounted=false; }
    catch { console.error('Could not detach test volume');process.exitCode=1; }
  }
  if(!mounted) try { rmSync(root,{recursive:true,force:true,maxRetries:8,retryDelay:300}); }
  catch { console.error('Test directory cleanup failed');process.exitCode=1; }
}
