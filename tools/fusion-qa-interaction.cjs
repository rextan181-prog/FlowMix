// Interaction coverage for the Studio layout regression. Edge fixture, no real endpoints.
const { withBrowser } = require('./fusion-qa-driver.cjs')
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')

withBrowser('dist', 'interaction', async ({open, read, mouse, wait, key, until, shot, click, errors, out}) => {
  const report = []
  function pass(name, facts) {
    report.push({ name, facts })
    fs.writeFileSync(path.join(out, 'report.json'), JSON.stringify(report, null, 2))
    console.log('PASS', name)
  }
  const opts = { lang:'ru', mode:'studio', design:'fusion', count:5, rack:true }
  const tool = async name => {
    await read(t => document.querySelector('.fm-tools button[data-tool="'+t+'"]').focus(), name)
    await key('Enter',13)
    await until(() => document.querySelector('.fm-drawer')?.dataset.open === 'true')
    await wait(335)
    assert.ok(await read(() => document.activeElement.closest('.fm-inspector') !== null))
  }
  const close = async name => {
    await key('Escape',27)
    await until(() => document.querySelector('.fm-drawer')?.dataset.open === 'false')
    await wait(280)
    assert.deepEqual(await read(() => [document.activeElement.dataset.tool, document.querySelector('.fm-inspector').inert]), [name,true])
  }
  try {
    await open(opts)
    await tool('eq')
    await key('Tab',9)
    assert.ok(await read(() => document.activeElement.matches('.fm-inspector button')))
    await close('eq')
    pass('Tab / Escape and focus return')
    await tool('matrix')
    await click('.fm-maximize')
    await wait(300)
    assert.equal(await read(() => document.querySelector('.mx-main').offsetWidth),0)
    await shot('routing-expanded')
    await click('.fm-maximize')
    await wait(300)
    assert.ok(await read(() => document.querySelector('.mx-main').offsetWidth>900))
    const height = await read(() => {document.querySelector('.fm-divider').focus();return document.querySelector('.fm-drawer').offsetHeight})
    await key('ArrowUp',38)
    await wait(100)
    assert.equal(await read(() => document.querySelector('.fm-drawer').offsetHeight),height+12)
    await key('Enter',13)
    await wait(150)
    assert.equal(await read(() => document.querySelector('.fm-drawer').offsetHeight),height)
    assert.deepEqual(await read('qa.writes()'),[])
    pass('Matrix expand, restore and resize',height)
    await close('matrix')
    await tool('eq')
    const route = await read(() => {
      const nodes = [...document.querySelectorAll('.mx-bus .mx-slider')]
      nodes[1].focus()
      return nodes.map(node => node.getAttribute('aria-label'))
    })
    assert.equal(route.length,7)
    await key('ArrowLeft',37)
    await until('qa.writes().length>0')
    const cmd = await read('qa.writes().at(-1)')
    assert.equal(cmd.cmd,'set_device_volume')
    assert.equal(cmd.args.deviceId,'render-B')
    assert.equal(cmd.args.volume,.49)
    pass('Second device volume with EQ open',cmd.args)
    // Escape while a live mixer control is focused should leave that control alone.
    await key('Escape',27)
    await wait(300)
    assert.ok(await read(() => document.activeElement === document.querySelectorAll('.mx-bus .mx-slider')[1]))
    for (const mode of ['studio','simple']) {
      await open({...opts,mode})
      if (mode === 'simple') {
        await read(() => {qa.snap.groups[0].balance=-.6;qa.emit('audio://sessions',qa.snap)})
      }
      await until(() => !!document.querySelector('.mx-balance'))
      await wait(125)
      const info = () => read(() => {
        const slider = document.querySelector('.mx-balance')
        const r=slider.querySelector('.mx-balance-track').getBoundingClientRect()
        const b=slider.getBoundingClientRect()
        return {left:r.left,top:r.top+r.height/2,width:r.width,height:b.height,
          value:+slider.getAttribute('aria-valuenow'),whole:b.width,strip:slider.closest('.mx-channel').clientWidth}
      })
      const start=await info()
      assert.ok(start.height>=28 && start.width>68,JSON.stringify(start))
      if(mode==='studio')assert.ok(start.whole>=start.strip-20)
      const at = p => start.left + start.width*p
      await mouse('mousePressed',at(.07),start.top,1,'left')
      const values=[]
      for (let i=2;i<=18;i++){
        await mouse('mouseMoved',at(i/20),start.top,1)
        if(i===12) {
          await read(() => {
            const stale=structuredClone(qa.snap)
            stale.groups[0].balance=-.92
            qa.emit('audio://sessions',stale)
          })
        }
        await wait(20)
        const step=await info()
        assert.ok(Math.abs(step.width-start.width)<.5)
        assert.ok(Math.abs(step.left-start.left)<.5)
        assert.ok(Math.abs(step.value-(i*10-100))<=3,JSON.stringify({i,step}))
        values.push(step.value)
      }
      await mouse('mouseReleased',at(.9),start.top,0,'left')
      await wait(310)
      const finish = await info()
      assert.equal(finish.value,values.at(-1))
      assert.deepEqual(await read('Array.from(new Set(qa.writes().map(c=>c.cmd)))'),['set_app_balance'])
      assert.equal(await read('qa.writes().at(-1).args.appKey===qa.snap.groups[0].app_key'),true)
      await key('Enter',13)
      await key('ArrowRight',39)
      assert.equal((await info()).value,1)
      await key('ArrowLeft',37,8)
      assert.equal((await info()).value,-9)
      await key('Enter',13)
      await wait(290)
      assert.equal((await info()).value,0)
      assert.deepEqual(errors,[])
      pass('L/R drag, stale snapshot, center and keyboard '+mode,{start,values})
    }
    for (const width of [900,610,420]){
      await open({...opts,width,height:width===900?650:460,dpi:width===420?2:1.5,reduced:width!==610})
      await tool('matrix')
      await click('.fm-maximize')
      await wait(250)
      const facts=await read(async()=>{
        const el=document.querySelector('.fp-route-scroll')
        const cell=el.querySelector('tbody td:first-child')
        const x=cell.getBoundingClientRect().left
        el.scrollLeft=el.scrollWidth
        await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))
        return {delta:Math.abs(x-cell.getBoundingClientRect().left),scrolled:el.scrollLeft,overflow:el.scrollWidth-el.clientWidth}
      })
      assert.ok(facts.delta<1 && (facts.overflow===0 || facts.scrolled>0), JSON.stringify(facts))
      await shot('matrix-'+width)
      await close('matrix')
      await tool('ducking')
      await key('Tab',9)
      assert.ok(await read(() => !!document.activeElement.closest('.fm-inspector')))
      await close('ducking')
      assert.deepEqual(await read('qa.writes()'),[])
      assert.deepEqual(errors,[])
      pass('Sticky matrix and keyboard '+width,facts)
    }
  } catch(e) {
    await shot('failed').catch(()=>{})
    throw e
  }
}).catch(e=>{console.error(e);process.exitCode=1})
