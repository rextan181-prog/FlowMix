const assert = require('node:assert/strict')
async function wizard({ open, read, click, wait, key, until, shot }, row) {
  const { scenario } = row.opts
  const opts = { firstRun: true, duplicates: true, ...(scenario === 'nodevice' ? {
    width: 420, height: 380, dpi: 2, lang: 'ru', noDevices: true, count: 0, reduced: true,
  } : {}) }
  const step = async n => {
    await until('document.querySelector(".fm-onboarding")?.dataset.step === "' + n + '"')
    await wait(245)
    const state = await read(() => {
      const root = document.querySelector('.fm-onboarding')
      return {
        number: root.dataset.step, active: root.contains(document.activeElement), focus: document.activeElement?.tagName,
        overflow: root.scrollWidth - root.clientWidth, mutations: qa.writes().map(c => c.cmd),
      }
    })
    row.steps.push(state)
    if (scenario === 'complete' || (scenario === 'nodevice' && n === 4)) await shot('wizard-' + scenario + '-' + n)
    assert.equal(state.overflow, 0)
    assert.deepEqual(state.mutations.filter(c => c !== 'set_preferences'), [])
  }
  const press = name => click('[data-ob=' + name + ']')
  row.steps = []
  await open(opts)
  await step(1)
  await key('Tab', 9)
  assert.ok(await read('document.querySelector(".fm-onboarding").contains(document.activeElement)'))
  if (scenario === 'complete') {
    await click('.ob-languages button[lang=ru]')
    await until('document.documentElement.lang==="ru" && qa.cfg.language==="ru"')
  }
  if (scenario === 'skip') {
    await press('skip')
    await wait(350)
    await until('!document.querySelector(".fm-onboarding")')
    row.writes = await read('qa.writes().map(c=>c.cmd)')
    assert.deepEqual(row.writes, ['complete_onboarding'])
    return
  }
  for (let i = 2; i <= 4; i++) {
    await press('next')
    await step(i)
    if (scenario === 'complete' && i === 2) {
      await click('.fm-onboarding [data-skin=fusion] input')
      await click(() => document.querySelectorAll('.fm-onboarding .ob-layout input[type=radio]')[1])
      await click('.ob-demo input[type=range]')
      await key('ArrowLeft', 37)
      await wait(120)
    }
    if (scenario === 'complete' && i === 3) {
      await click(() => document.querySelectorAll('.fm-onboarding input[type=radio]')[2])
      await wait(220)
    }
    if (scenario === 'later' && i === 3) {
      await press('close')
      await wait(220)
      await press('later')
      await wait(350)
      assert.deepEqual(await read('qa.writes().map(c=>c.cmd)'), [])
      await open({ ...opts, reset: false })
      await step(3)
      return
    }
  }
  if (scenario === 'complete') {
    row.labels = await read(() => {
      const labels = []
      for (const flow of ['render', 'capture']) {
        const select = document.querySelector('[data-ob=' + flow + ']')
        const list = [...select.options].filter(o => o.value.startsWith(flow + '-'))
        labels.push(list.map(o => o.textContent))
        select.value = flow + '-B'
        select.dispatchEvent(new Event('change', { bubbles: true }))
      }
      return labels
    })
    for (const labels of row.labels) assert.equal(new Set(labels).size, 2)
  }
  await press('next')
  await step(5)
  if (scenario === 'complete') {
    assert.ok(await read('document.querySelector("[data-ob=finish]").disabled'))
    await press('consent')
    await wait(120)
    assert.deepEqual(await read('qa.writes().filter(c=>c.cmd==="set_default_device")'), [])
  }
  if (scenario === 'denied') await read('qa.reject.complete_onboarding=1')
  await press('finish')
  await wait(375)
  if (scenario === 'denied') {
    await shot('wizard-denied')
    row.denied = await read(() => ({
      stillOpen: !!document.querySelector('.fm-onboarding'), complete: qa.cfg.onboarding_completed,
      error: document.body.innerText.includes('QA_WRITE_DENIED') || !!document.querySelector('.fm-onboarding [role=alert]'),
    }))
    assert.deepEqual(row.denied, { stillOpen: true, complete: false, error: true })
    await press('finish')
    await wait(375)
  }
  await until('!document.querySelector(".fm-onboarding")')
  row.final = await read(() => ({
    commands: qa.writes().map(c => c.cmd), complete: qa.cfg.onboarding_completed,
    out: qa.snap.default_output_id, mic: qa.snap.default_input_id,
    calls: qa.writes().filter(c => c.cmd === 'set_default_device').map(c => c.args),
  }))
  assert.ok(row.final.complete)
  assert.deepEqual(row.final.commands.filter(c => !['complete_onboarding', 'set_preferences', 'set_default_device'].includes(c)), [])
  if (scenario === 'complete') {
    assert.equal(await read('localStorage.getItem("flowmix.theme")'), 'daylight')
    assert.equal(await read('localStorage.getItem("flowmix.viewMode")'), 'studio')
    assert.equal(await read('localStorage.getItem("flowmix.design")'), 'fusion')
    assert.equal(row.final.out, 'render-B')
    assert.equal(row.final.mic, 'capture-B')
    assert.equal(row.final.calls.length, 2)
    await open({ firstRun: false, reset: false })
    assert.ok(await read('!document.querySelector(".fm-onboarding")'))
  } else assert.equal(row.final.calls.length, 0)
}
module.exports = { wizard }
