// Linux process-pipe calibration. One outstanding word, one checked reply.
// No client input, payloads or host identifiers are recorded.
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {readFileSync} from 'node:fs';
import {arch, release} from 'node:os';
import {setImmediate as yieldLoop} from 'node:timers/promises';
import assert from 'node:assert/strict';
const mode = process.argv[2];
const read = name => readFileSync('/sys/fs/cgroup/'+name, 'utf8').trim();
const [quota, period] = read('cpu.max').split(' ');
const allowed = read('cpuset.cpus.effective');
if (mode==='quota') assert.equal(+quota,+period);
if (mode==='pinned') assert.equal(allowed,'0');
if (mode==='default') assert.equal(quota,'max');
const stats = () => Object.fromEntries(read('cpu.stat').split('\n').map(r=>r.split(' ')));
const child = code => spawn(process.execPath,['-e',code],{stdio:['pipe','pipe','inherit']});
const relay=child(`
let pending=Buffer.alloc(0);
process.stdin.on('data',chunk=>{
  pending=Buffer.concat([pending,chunk]);
  while(pending.length>=8){
    const response=Buffer.alloc(8);
    response.writeBigUInt64LE(pending.readBigUInt64LE()+1n);
    process.stdout.write(response);
    pending=pending.subarray(8);
  }
});`);
const replies=relay.stdout[Symbol.asyncIterator]();
const clock=process.hrtime.bigint;
async function exchange(i) {
  const request=Buffer.alloc(8);
  request.writeBigUInt64LE(BigInt(i));
  relay.stdin.write(request);
  let word=Buffer.alloc(0);
  while(word.length<8){
    const r=await replies.next();
    assert(!r.done);
    word=Buffer.concat([word,r.value]);
  }
  assert.equal(word.length,8);
  assert.equal(word.readBigUInt64LE(),BigInt(i+1));
}
const watchdog=setTimeout(()=>process.exit(1),120000);
try {
  for(const load of ['idle','cpu']){
    const busy=load==='cpu'?child(`
      process.stdout.write("ready");
      let n=0;
      for(;;) if (++n===100000000) n=0;
    `):null;
    try {
      if(busy) await once(busy.stdout,'data');
      for(let trial=0;trial<3;trial++){
        for(let i=0;i<32;i++)await exchange(i);
        const samples=[];
        const before=stats();
        const start=clock();
        for(let i=0;i<1024;i++){
          if(i%16===0)await yieldLoop();
          const t=clock();
          await exchange(i);
          samples.push(Number(clock()-t));
        }
        const elapsed=Number(clock()-start);
        const after=stats();
        if(busy) assert.equal(busy.exitCode,null);
        samples.sort((a,b)=>a-b);
        assert.equal(samples.length,1024);
        console.log([mode,arch(),release(),process.version,quota,period,allowed,load,trial,elapsed,
          after.usage_usec-before.usage_usec,after.nr_throttled-before.nr_throttled,
          samples.length,...[511,972,1013,1022,1023].map(i=>samples[i])].join(','));
      }
    } finally { if(busy){const stopped=once(busy,'exit');busy.kill();await stopped;} }
  }
} finally {relay.stdin.end();clearTimeout(watchdog);}
