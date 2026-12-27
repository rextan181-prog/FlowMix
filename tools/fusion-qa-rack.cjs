// Production bundle and offline fixture only. Measure each visible inspector page,
// including its internal scroll frames; document overflow alone misses narrow columns.
const fs = require('node:fs')
const path = require('node:path')
const { withBrowser } = require('./fusion-qa-driver.cjs')
const assert = require('node:assert/strict')
// Called using read(inspectBanks) after the inspector transition settles.
// Only evaluate with a known 5-app, 7-endpoint, unlocked fixture.
function inspectBanks() {
  const box = el => {
    const {left,top,width,height} = el.getBoundingClientRect()
    return [left,top,width,height].map(Math.round)
  }
  const bank = cls => [...document.querySelectorAll('.mx-main ' + cls)].map(el => {
    const slider = [...el.querySelectorAll('[role=slider],input[type=range]')].find(x =>
      x.getAttribute('aria-orientation') === 'vertical' ||
      /volume|громкост/i.test(x.getAttribute('aria-label')||x.title||''))
    if (!slider) return { text: el.innerText.slice(0,40), missing: true }
    const rect = slider.getBoundingClientRect()
    const vertical = rect.height > rect.width
    const hits = [.12,.5,.88].map(p => {
      const px=rect.left+rect.width*(vertical ? .5 : p)
      const py=rect.top+rect.height*(vertical ? p : .5)
      const target = document.elementFromPoint(px,py)
      return !!target && (target===slider || slider.contains(target))
    })
    return {name:slider.getAttribute('aria-label'),rect:box(slider),hits,
      usable:hits.every(Boolean) && Math.max(rect.width,rect.height) >= 70 &&
        Math.min(rect.width,rect.height)>=18}
  })
  return {apps:bank('.mx-channel'), devices:bank('.mx-bus'),
    blocked:!!document.querySelector('.mx-main[inert]'), writes:qa.writes().map(c=>c.cmd)}
}
const label = process.argv[2] || 'inspector'
const strict = process.argv.includes('--strict')
const samples = [[1240,780,1],[900,650,1.25],[610,550,1.5],[420,380,2]]
withBrowser('dist', label, async ({open, read, wait, until, shot, errors, out}) => {
  const report = []
  for (const [width, height, dpi] of samples) {
    await open({ lang:'ru', design:'fusion', mode:'studio', count:5, longNames:true,
      rack:true, width,height,dpi })
    if (width===1240) await shot('closed')
    const tools = await read(() => [...document.querySelectorAll('.fm-tools button[data-tool]')].map(e=>e.dataset.tool))
    assert.ok(['ducking','hotkeys','midi','eq','matrix','rules'].every(t=>tools.includes(t)))
    const inspect = await read(() => {
      const first = document.querySelector('.mx-channel')
      return [...first.querySelectorAll('[role=slider],input[type=range],button')].map(el=>({
        width:Math.round(el.getBoundingClientRect().width), height:Math.round(el.getBoundingClientRect().height),
        label:el.getAttribute('aria-label') || el.title, cls:el.className,
      }))
    })
    for (const tool of tools) {
      await read(t => document.querySelector('.fm-tools button[data-tool="'+t+'"]').click(), tool)
      await until(() => !!document.querySelector('.fm-drawer[data-open=true] .fm-page:not([hidden])'))
      await wait(355)
      const banks = await read(inspectBanks)
      const reach = await read(async () => {
        const list = [...document.querySelectorAll('.mx-channel .mx-slider,.mx-bus .mx-slider')]
        const inaccessible = []
        if (innerWidth < 900) {
          for (const el of list) {
            el.scrollIntoView({block:'center',inline:'center',behavior:'instant'})
            await new Promise(resolve=>requestAnimationFrame(resolve))
            const r=el.getBoundingClientRect()
            const target=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2)
            if (!target || !el.contains(target)) inaccessible.push(el.getAttribute('aria-label'))
          }
          document.querySelector('.fm-inspector').scrollIntoView({block:'center',behavior:'instant'})
        }
        return inaccessible
      })
      const result = await read(() => {
        const panel = document.querySelector('.fm-inspector')
        const view = panel.querySelector('#flowmix-dock-controls')
        const page = view.querySelector('.fm-page:not([hidden])')
        const extent = el => {
          const r = el.getBoundingClientRect()
          return [Math.round(r.width),Math.round(r.height),el.scrollWidth,el.scrollHeight]
        }
        const item = el => ({
          tag:el.tagName,cls:el.className?.toString()?.slice(0,120),text:el.innerText?.trim()?.slice(0,72),
          size:extent(el),css:getComputedStyle(el).overflowX,
        })
        const nodes = [...page.querySelectorAll('*')].filter(el=>el instanceof HTMLElement && el.getBoundingClientRect().width > 0)
        const columns = []
        const walker = document.createTreeWalker(page, NodeFilter.SHOW_TEXT)
        let n
        while ((n=walker.nextNode())) {
          const el = n.parentElement
          if (!el.offsetWidth || el.closest('svg,option,select,script,style,[hidden]')) continue
          const t = n.textContent.trim()
          if (!t || t.length < 3) continue
          const r = document.createRange()
          r.selectNodeContents(n)
          const lines = [...r.getClientRects()].filter(a=>a.width>0)
          if (lines.length > 1 && (t.length / lines.length < 3.2 || (lines.length >= 4 && Math.max(...lines.map(a=>a.width)) < 45))) columns.push(item(el))
        }
        return {panel:extent(panel),viewport:extent(view),page:extent(page),
          columns, localScroll:nodes.filter(el=>/(auto|scroll)/.test(getComputedStyle(el).overflowY+' '+getComputedStyle(el).overflowX) && (el.scrollWidth > el.clientWidth+2 || el.scrollHeight > el.clientHeight+2)).map(item).slice(0,15),
          smallSelects:nodes.filter(el=>el.tagName==='SELECT' && el.offsetWidth < 60).map(item),
          overflow:view.scrollWidth-view.clientWidth, writes:qa.writes().map(i=>i.cmd),errors:qa.unsupported}
      })
      const name = width+'-'+tool
      await shot(name)
      report.push({name,inspect,banks,reach, ...result,rendererErrors:errors.slice()})
      fs.writeFileSync(path.join(out,'report.json'),JSON.stringify(report,null,2))
      console.log(name, 'viewport', result.viewport.join(','), 'vertical words', result.columns.map(x=>x.text), 'tiny selects', result.smallSelects.length, 'overflow', result.overflow)
    }
  }
  if (strict) for (const r of report) {
    assert.deepEqual(r.reach,[],r.name+' inaccessible after scroll')
    assert.equal(r.columns.length,0,r.name+' broken labels')
    assert.ok(r.overflow <= 2,r.name+' overflow')
    assert.deepEqual(r.writes,[],r.name+' unexpected change')
    assert.deepEqual(r.rendererErrors,[],r.name+' renderer error')
    assert.deepEqual(r.errors,[],r.name+' unsupported command')
    if (r.name.startsWith('1240-') || r.name.startsWith('900-')) {
      assert.equal(r.banks.devices.length,7)
      assert.equal(r.banks.apps.length,5)
      for (const fader of [...r.banks.devices,...r.banks.apps]) assert.ok(fader.usable,r.name+' blocked '+JSON.stringify(fader))
    }
  }
}).catch(e=>{ console.error(e);process.exitCode=1 })
