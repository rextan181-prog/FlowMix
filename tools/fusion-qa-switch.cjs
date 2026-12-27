// Run the actual production entry point with a fresh Edge profile and the offline IPC fixture.
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { withBrowser } = require('./fusion-qa-driver.cjs')

withBrowser('dist', 'switch', async ({ open, read, click, wait, until, key, shot, errors, out }) => {
  const report = []
  const audio = () => read(() => ({
    master: qa.snap.master_volume, input: qa.snap.default_input_id, output: qa.snap.default_output_id,
    groups: qa.snap.groups.map(g => [g.app_key, g.volume, g.output_device_id]),
    profile: qa.snap.active_profile_id, profiles: qa.cfg.profiles, routes: qa.cfg.routes,
    writes: qa.writes().map(c => c.cmd), unsupported: qa.unsupported,
  }))
  const check = async (design, mode, theme, name) => {
    await until(() => !!document.querySelector('[data-design][data-view]'))
    const actual = await read(() => {
      const root = document.querySelector('[data-design][data-view]')
      return {
        design: root.dataset.design, mode: root.dataset.view, theme: document.documentElement.dataset.theme,
        settings: root.querySelectorAll('header button[aria-label="Settings"]').length,
        wizard: !!document.querySelector('.fm-onboarding'),
        overflow: Math.max(0, document.documentElement.scrollWidth - innerWidth),
      }
    })
    assert.deepEqual(actual, { design, mode, theme, settings: 1, wizard: false, overflow: 0 })
    assert.deepEqual(errors, [])
    await shot(name)
    report.push({ name, ...actual })
    console.log('PASS', name)
  }
  try {
    await open({ legacy: true, lang: 'en', theme: 'amber' })
    await check('classic', 'studio', 'amber', 'upgrade')
    assert.equal(await read('localStorage.getItem("flowmix.design")'), null)
    await open({ design: 'classic', mode: 'simple', lang: 'en' })
    const before = await audio()
    assert.deepEqual(before.writes, [])
    await check('classic', 'simple', 'midnight-violet', 'classic-simple')
    const settings = async () => {
      await click('header button[aria-label="Settings"]')
      await until(() => !!document.querySelector('.ob-skins'))
      await wait(240)
    }
    const dismiss = async () => {
      await key('Escape', 27)
      await until(() => !document.querySelector('.ob-skins'))
      await wait(240)
    }
    await settings()
    await click('[data-skin=fusion] input')
    await shot('settings-draft')
    await dismiss()
    await check('classic', 'simple', 'midnight-violet', 'draft-cancel')
    const steps = [
      ['fusion', 'simple', 'midnight-violet', 'fusion-simple'],
      ['fusion', 'studio', 'midnight-violet', 'fusion-studio'],
      ['fusion', 'studio', 'daylight', 'fusion-light'],
      ['classic', 'studio', 'daylight', 'classic-studio'],
      ['classic', 'simple', 'graphite', 'classic-dark'],
      ['fusion', 'simple', 'amber', 'fusion-amber'],
    ]
    for (const [design, mode, theme, name] of steps) {
      await settings()
      await click('[data-skin=' + design + '] input')
      await click(mode === 'simple'
        ? () => document.querySelectorAll('.ob-layout input[type=radio]')[0]
        : () => document.querySelectorAll('.ob-layout input[type=radio]')[1])
      const ix = ['midnight-violet', 'graphite', 'daylight', 'amber'].indexOf(theme)
      await read(i => document.querySelectorAll('input[name$="-theme"]')[i].setAttribute('data-test-pick', ''), ix)
      await click('[data-test-pick]')
      await click(() => [...document.querySelectorAll('button')].find(x => x.innerText.trim() === 'Save appearance'))
      await until(() => !!localStorage.getItem('flowmix.design'))
      await wait(285)
      await dismiss()
      await check(design, mode, theme, name)
      assert.deepEqual(await audio(), before)
    }
    await open({ reset: false, dpi: 1.25 })
    await check('fusion', 'simple', 'amber', 'restart-125')
    fs.writeFileSync(path.join(out, 'report.json'), JSON.stringify({ report, unchanged: before }, null, 2))
  } catch (e) {
    await shot('failed').catch(() => {})
    throw e
  }
}).catch(e => { console.error(e); process.exitCode = 1 })
