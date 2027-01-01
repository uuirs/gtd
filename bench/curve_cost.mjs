// Reprice measured token buckets for the January 1, 2027 run only.
// DeepSeek mainland China pricing, CNY per million tokens.
// https://api-docs.deepseek.com/zh-cn/quick_start/pricing/
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";
import assert from "node:assert/strict";
const dir = resolve(process.argv[2]);
const rows = f => readFileSync(resolve(dir,f),"utf8").trim().split("\n").filter(Boolean).map(x=>JSON.parse(x));
const usage=rows("usage.jsonl");
const scores=JSON.parse(readFileSync(resolve(dir,"report.json")));
assert.equal(scores.config.model,"deepseek-flash");
const votes=rows("votes.jsonl").filter(x=>x.usd);
const sum=(xs,fn)=>xs.reduce((a,x)=>a+fn(x),0);
const input=x=>x.input+x.cacheRead;
function cny(x){
  const day=new Date(Date.parse(x.at)+8*3600000).toISOString().slice(0,10);
  assert.equal(day,"2027-01-01","Check the tariff for this date before repricing");
  assert.equal(x.cacheWrite,0);
  assert(Math.abs(x.usd-(x.input*.3+x.cacheRead*.006+x.output*1.2)/1e6)<1e-8);
  return (x.input+x.cacheRead*0.02+x.output*4)/1e6;
}
const cost=xs=>sum(xs,cny);
const total=cost(usage)+cost(votes);
const aggregates=xs=>({
 calls:xs.length, inputMiss:sum(xs,x=>x.input), inputHit:sum(xs,x=>x.cacheRead),
 output:sum(xs,x=>x.output),cny:cost(xs),coldCny:sum(xs,x=>(input(x)+4*x.output)/1e6)
});
const arms=["gtd","handoff","compact"];
const summary = {start:usage[0].at,end:votes.at(-1).at,
  pricingCnyPerMillion:{hit:0.02,miss:1,output:4},total,
  workload:aggregates(usage),judge:aggregates(votes),
  arms:Object.fromEntries(arms.map(a=>[a,aggregates(usage.filter(x=>x.arm===a))])),
  checkpoints:[],observations:scores.observations};
for(const s of scores.stats){
  const {arm,topics,correct,n,probeTools}=s;
  assert.equal(n,8);
  const rs=usage.filter(x=>x.arm===arm&&x.topics<=topics);
  const writes=rs.filter(x=>x.phase==="write");
  const comp=rs.filter(x=>x.phase==="summary");
  const query=rs.filter(x=>x.phase==="probe"&&x.topics===topics);
  const qInputs=scores.config.ids.slice(0,8).map(id=>sum(query.filter(x=>x.id===id),input));
  assert(qInputs.every(x=>x>0));
  const calls=Object.create(null);
  for(const tool of query.flatMap(x=>x.tools))calls[tool]=(calls[tool]||0)+1;
  summary.checkpoints.push({topics,arm,correct,n,probeTools,calls,
    rounds:new Set(writes.map(x=>x.round)).size,summaryCalls:comp.length,
    summaryCapped:comp.filter(x=>x.stop==="length").length,
    maxSummaryTokens:Math.max(0,...comp.map(x=>x.output)),
    inputPerQuery:sum(query,input)/n,qInputs,
    writeCny:cost(writes),compactCny:cost(comp),probeCny:cost(query),
    checkpointCny:cost(writes)+cost(comp)+cost(query),cumulativeCny:cost(rs),
    coldCny:aggregates([...writes,...comp,...query]).coldCny});
}
assert.equal(summary.checkpoints.length,15);
assert(Math.abs(sum(summary.checkpoints.filter(x=>x.topics===128),x=>x.cumulativeCny)+summary.judge.cny-total)<1e-8);
for(const f of ["limits","tool-errors"]){
  const events=existsSync(resolve(dir,f+".jsonl"))?rows(f+".jsonl"):[];
  summary[f]=Object.fromEntries(arms.map(arm=>[arm,events.filter(x=>x.arm===arm).length]));
}
writeFileSync(resolve(dir,"curve.json"),JSON.stringify(summary,null,2)+"\n");
console.log({total,arms:summary.arms,judge:summary.judge,limits:summary.limits,errors:summary["tool-errors"]});
console.table(summary.checkpoints.map(({topics,arm,correct,inputPerQuery,probeCny,checkpointCny,cumulativeCny})=>({topics,arm,correct,inputPerQuery,probeCny,checkpointCny,cumulativeCny})));
