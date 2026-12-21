// Build a self-contained notice file, using the resolved dependency metadata.
import fs from 'node:fs';
import path from 'node:path';
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const sources=new Map(),notices=new Map(),lines=[];
function collect(dir){
  const info=JSON.parse(execFileSync('cargo',['metadata','--locked','--offline','--format-version','1','--filter-platform','x86_64-pc-windows-msvc'],{cwd:dir,maxBuffer:32*1024*1024}));
  for(const p of info.packages.filter(x=>x.source)){
    sources.set(p.name+'@'+p.version,{dir:path.dirname(p.manifest_path),license:p.license,url:'https://crates.io/crates/'+p.name+'/'+p.version,repo:p.repository});
  }
}
collect('.'); collect('battlemage'); collect('launcher/src-tauri');
for(const name of ['@tauri-apps/api','@tauri-apps/plugin-dialog']){
  const dir='launcher/node_modules/'+name,p=JSON.parse(fs.readFileSync(dir+'/package.json'));
  sources.set(name+'@'+p.version,{dir,license:p.license,url:'https://www.npmjs.com/package/'+name+'/v/'+p.version});
}
for(const name of ['opus-1.5.2','libdeflate-1.27'])sources.set(name,{dir:'third-party/'+name,license:'see COPYING',url:'third-party/'+name});
sources.set('Archivo',{dir:'launcher/src/fonts',license:'OFL-1.1',url:'https://github.com/Omnibus-Type/Archivo'});
for(const [name,p] of [...sources].sort(([a],[b])=>a.localeCompare(b,'en'))){
  let found=fs.readdirSync(p.dir,{withFileTypes:true}).filter(f=>f.isFile()&&/^(?:copyright|license|licence|notice|copying|ofl)(?:[-._]|$)/i.test(f.name)).map(f=>path.join(p.dir,f.name));
  if(!found.length){
    const vcs=JSON.parse(fs.readFileSync(path.join(p.dir,'.cargo_vcs_info.json')));
    const rev=vcs.git.sha1;
    if(!/^[a-f0-9]{40}$/.test(rev)||!p.repo.startsWith('https://github.com/'))throw Error(name);
    const prefix=p.repo.replace('https://github.com/','https://raw.githubusercontent.com/')+'/'+rev+'/';
    const key=p.repo.split('/').at(-1)+'-'+rev;
    const file=path.resolve('target',key+'-notice.txt');
    if(p.license==='MPL-2.0'&&!fs.existsSync(file)){
      const r=await fetch('https://www.mozilla.org/media/MPL/2.0/index.815ca599c9df.txt',{signal:AbortSignal.timeout(10000)});
      const body=await r.text();
      if(r.ok&&body.trim().startsWith('Mozilla Public License Version 2.0')&&body.includes('Exhibit B'))fs.writeFileSync(file,body);
    }
    if(!fs.existsSync(file)){
      for(const suffix of ['LICENSE','LICENSE-MIT','LICENSE.txt','LICENSE.md','LICENSE-MIT.txt','COPYING']){
        const r=await fetch(prefix+suffix,{signal:AbortSignal.timeout(12000)});
        if(!r.ok)continue;
        const text=await r.text();
        if(!/copyright|permission is hereby|mozilla public license|redistribution and use/i.test(text))continue;
        fs.writeFileSync(file,text);console.log(name,prefix+suffix);break;
      }
    }
    if(!fs.existsSync(file)){console.error('Missing',name,prefix);process.exitCode=1;continue}
    found=[file];
  }
  const ids=found.sort().map(file=>{
    const text=fs.readFileSync(file,'utf8').replaceAll('\r','').trim();
    if(!text||text.includes('\0'))throw Error(name);
    const id=createHash('sha256').update(text).digest('hex').slice(0,16);
    notices.set(id,text);return id;
  });
  lines.push(name+' | '+p.license+' | '+p.url+' | '+ids.join(', '));
}
if(!process.exitCode){
fs.writeFileSync('target/THIRD-PARTY-NOTICES.txt',['Akito X ARC 0.7.0 · Battlemage Edition','Windows x64 build and runtime dependency notices. Includes build tools. Unmodified crate sources are available at the versioned links below.','','Index',...lines,...[...notices].map(([k,v])=>'\n--- '+k+' ---\n'+v)].join('\n')+'\n');
console.log(sources.size,'packages',notices.size,'distinct notices');
}
