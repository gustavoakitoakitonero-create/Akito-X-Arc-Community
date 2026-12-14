// An interval can have a successful Present, no RGB change, or no usable
// readback. None of those observations alone certifies gameplay or scanout.
const header = 'frame,title_present,readable,changed_regions,all_dark,dispatches,shader_hits,shader_misses,shader_translate_us,pso_created,pso_loaded,pso_create_us,pso_load_us'
const counters = header.split(',').slice(5)
const numbers = line => line.split(',').map(v => {
  if (v === '') return null
  if (!/^\d+$/.test(v) || !Number.isSafeInteger(+v)) throw Error('Campo inválido na amostra da cena')
  return Number(v)
})
const total = () => Object.fromEntries(counters.map(k => [k,0]))

// Called after the interval CSV has passed the bounded producer validation.
export function inspectScene(csv, intervals) {
  const lines = csv.trimEnd().split(/\r?\n/)
  const frames = intervals.trimEnd().split(/\r?\n/).slice(1)
  if (lines.shift() !== header || !frames.length || lines.length !== frames.length)
    throw Error('Amostra da cena incompleta ou incompatível')
  let previous, changes=0, repeated=0, missing=0, gaps=0, dark=0
  let equalTime=0, darkTime=0, longestEqual=0, longestDark=0, lightChanges=0
  let longestEnd=null, darkEnd=null
  const all=total(), slow=total()
  const times = frames.map(l=>Number(l.split(',')[1]))
  const tail = new Set(times.map((_,i)=>i).sort((a,b)=>times[b]-times[a]).slice(0,Math.ceil(times.length/100)))
  for (let i=0; i<lines.length; ++i) {
    const [frame,title,readable,regions,black,...work] = numbers(lines[i])
    const contiguous = previous && title === previous.title + 1
    if (frame!==i+1 || !title || ![0,1].includes(readable) ||
        (readable ? ![0,1].includes(black) : black!==null) ||
        (regions!==null && (!readable || !contiguous || !previous.readable || regions>5)) ||
        work.length!==counters.length || work.some(v=>v==null))
      throw Error('Sequência ou leitura inválida da cena')
    if (previous && !contiguous) gaps++
    if (!readable) missing++
    if (regions===0) repeated++
    if (regions>0) {
      changes++
      if (+frames[i].split(',')[2]===0 && work[0]===0) lightChanges++
    }
    if (black===1) dark++
    equalTime = regions===0 ? equalTime+times[i] : 0
    // Do not include the interval before the first dark sample.
    darkTime = black===1 && previous?.black===1 && contiguous ? darkTime+times[i] : 0
    if (equalTime>longestEqual) { longestEqual=equalTime; longestEnd=frame }
    if (darkTime>longestDark) { longestDark=darkTime; darkEnd=frame }
    for (const [j,key] of counters.entries()) {
      all[key] += work[j]
      if (tail.has(i)) slow[key] += work[j]
      if (!Number.isSafeInteger(all[key])) throw Error('Contador fora de faixa')
    }
    previous={title,readable,black}
  }
  return {
    coverage: {readable:lines.length-missing, missing, discontinuities:gaps,
      comparable:changes+repeated, unpaired:lines.length-changes-repeated},
    rgb_change_intervals:changes, unchanged_intervals:repeated, changes_without_draw_or_dispatch:lightChanges,
    longest_unchanged_ms:longestEqual/1000, unchanged_end_frame:longestEnd,
    all_dark_observations:dark, longest_dark_ms:longestDark/1000, dark_end_frame:darkEnd,
    worker_counters:all, worker_counters_slowest_1pct:slow, slow_intervals:tail.size,
    note:'Amostragem parcial do plano base. Mudanças podem vir de ruído e da câmera. A repetição indica possível congelamento. Tarefas de compilação podem se sobrepor e terminar em outro intervalo.'
  }
}
