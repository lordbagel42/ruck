// Runs Slack's real web client against taut-mock and photographs it, to compare our app with it.
// No request reaches Slack's API and no cookie leaves this machine: only static files from the CDN
// and the client's HTML page load from the network.
//
//   slack-client [--light] [--mac] [--size WxH] [--css SELECTOR] [--tree SELECTOR] [--steps FILE.mjs] [--log] [--calls REGEX] OUT_DIR [SCENE...]
//   slack-client --acts FILE.json OUT_DIR [ACT...]
//
// Without a scene it takes all of them. --css prints the computed style and box of each match.
// --mac is Slack on macOS 26, which has rounder cards.
// --tree prints what a match holds: the box, fill, border, corners and text of each element.
// --steps runs the file's default function with the Playwright page.
// --calls prints the parameters of every call to a method that fits.
// --acts does what acts.mjs says, and writes the requests of each act.
// ENTERPRISE=1 is for a taut-mock with --enterprise. It prints the token of each method, and what
// the mock refused.

import { execSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { parseArgs } from 'node:util'
import { chromium } from 'playwright-core'
import acts from './acts.mjs'
import scenes from './scenes.mjs'
import stubs from './stubs.mjs'

const {
  values: opt,
  positionals: [outDir = '/tmp/shots/slack', ...names],
} = parseArgs({
  allowPositionals: true,
  options: {
    light: { type: 'boolean' },
    mac: { type: 'boolean' },
    acts: { type: 'string' },
    log: { type: 'boolean' },
    size: { type: 'string', default: '1280x800' },
    css: { type: 'string' },
    tree: { type: 'string' },
    steps: { type: 'string' },
    calls: { type: 'string' },
  },
})
const [width, height] = opt.size.split('x').map(Number)
const jobs = opt.acts
  ? []
  : opt.steps
    ? [
        [
          path.basename(opt.steps, '.mjs'),
          (await import(path.resolve(opt.steps))).default,
        ],
      ]
    : (names.length ? names : opt.css ? ['main'] : Object.keys(scenes)).map(
        (n) => [
          n,
          scenes[n] ??
            (() => {
              throw Error(
                `no scene ${n}; scenes: ${Object.keys(scenes).join(' ')}`
              )
            }),
        ]
      )
fs.mkdirSync(outDir, { recursive: true })
const MOCK = process.env.MOCK ?? 'http://127.0.0.1:4040',
  TEAM = 'T0MOCK0001',
  ME = 'U0ME'
// Slack's client keeps an entry for the organization beside the ones of its workspaces.
const enterprise = process.env.ENTERPRISE && {
  id: 'E0MOCK0001',
  name: 'Test Organization',
  url: 'https://test-organization.enterprise.slack.com/',
  domain: 'test-organization',
  token: `xoxc-mock-org-${ME}`,
  enterprise_api_token: `xoxc-mock-org-${ME}`,
  user_id: 'W0ME',
}
// Answers name the mock's address, which the page must see as Slack's.
const out = (s) =>
  s
    // The media server of a huddle keeps its address, because WebRTC cannot go through here.
    .replaceAll(
      `${MOCK.replace('http', 'ws')}/rtm`,
      'wss://wss-primary.slack.com/rtm'
    )
    .replaceAll(`${MOCK}/cache/`, 'https://edgeapi.slack.com/cache/')
    .replaceAll(MOCK, 'https://test-workspace.slack.com')
const exe = execSync(
  'ls -d ~/.agent-browser/browsers/chrome-*/chrome | sort -V | tail -1'
)
  .toString()
  .trim()
const LC = Math.floor(Date.now() / 1000)
const browser = await chromium.launch({
  executablePath: exe,
  args: [
    // Huddles use a made-up microphone and camera, and a media server on this machine.
    '--use-fake-device-for-media-stream',
    '--use-fake-ui-for-media-stream',
    '--disable-features=LocalNetworkAccessChecks,WebRtcHideLocalIpsWithMdns',
    '--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4',
  ],
})
const context = await browser.newContext({
  permissions: ['notifications', 'microphone', 'camera'],
  bypassCSP: true,
  viewport: { width, height },
  deviceScaleFactor: 2,
  colorScheme: opt.light ? 'light' : 'dark',
  userAgent: `Mozilla/5.0 (${opt.mac ? 'Macintosh; Intel Mac OS X 10_15_7' : 'X11; Linux x86_64'}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36`,
  serviceWorkers: 'block',
})
await context.addCookies([
  { name: 'lc', value: String(LC), domain: '.slack.com', path: '/' },
  {
    name: 'd',
    value: `xoxd-mock-${ME}`,
    domain: '.slack.com',
    path: '/',
    httpOnly: true,
    secure: true,
  },
])
if (opt.mac)
  await context.addInitScript(() => {
    navigator.userAgentData.getHighEntropyValues = async () => ({
      platform: 'macOS',
      platformVersion: '26.0.0',
    })
  })
const seen = {}
const tokens = new Set()
await context.addInitScript(
  ([TEAM, ME, LC, theme, enterprise]) => {
    const icon = { image_default: true }
    const whole = enterprise && {
      [enterprise.id]: { user_locale: 'en-US', icon, ...enterprise },
    }
    const inside = enterprise && {
      enterprise_id: enterprise.id,
      enterprise_name: enterprise.name,
      enterprise_api_token: enterprise.token,
      user_id: enterprise.user_id,
    }
    localStorage.setItem(
      'localConfig_v2',
      JSON.stringify({
        teams: {
          ...whole,
          [TEAM]: {
            id: TEAM,
            name: 'Test Workspace',
            url: 'https://test-workspace.slack.com/',
            domain: 'test-workspace',
            token: `xoxc-mock-${ME}`,
            user_id: ME,
            user_locale: 'en-US',
            icon,
            color: '#4a154b',
            ...inside,
          },
        },
        orderedTeamIds: [enterprise?.id ?? TEAM],
        lastActiveTeamId: enterprise?.id ?? TEAM,
        isTeamsMigrated: true,
        lc: LC,
        lastFetched: Date.now(),
      })
    )
    localStorage.setItem('slack-client-theme', theme)
  },
  [TEAM, ME, LC, opt.light ? 'light' : 'dark', enterprise]
)
await context.route('**/*', async (route) => {
  const req = route.request(),
    url = new URL(req.url())
  const asset = async (path) => {
    const r = await fetch(new URL(path, MOCK), {
      headers: {
        cookie: `d=xoxd-mock-${ME}`,
        authorization: `Bearer xoxc-mock-${ME}`,
      },
    })
    return route.fulfill({
      status: r.status,
      contentType: r.headers.get('content-type') ?? 'image/png',
      headers: { 'access-control-allow-origin': '*' },
      body: Buffer.from(await r.arrayBuffer()),
    })
  }
  if (url.hostname === 'ca.slack-edge.com')
    return asset(`/public/avatar/${url.pathname.split('-')[1]}.png`)
  if (url.hostname === 'slack-imgs.com')
    return asset(new URL(url.searchParams.get('url'), MOCK).pathname)
  if (url.hostname.endsWith('slack-edge.com')) return route.continue()
  if (
    url.hostname === 'app.slack.com' &&
    req.method() === 'GET' &&
    !url.pathname.startsWith('/api')
  ) {
    // No cookie leaves this machine.
    const headers = { ...req.headers() }
    delete headers.cookie
    return route.continue({ headers })
  }
  if (url.pathname.includes('/api/')) {
    const method = url.pathname.split('/api/')[1].replace(/\/$/, '')
    let form = {}
    const body = req.postData() ?? ''
    if (body.includes('form-data;'))
      for (const m of body.matchAll(/name="([^"]+)"\r\n\r\n([\s\S]*?)\r\n--/g))
        form[m[1]] = m[2]
    else
      try {
        form = JSON.parse(body)
      } catch {
        form = Object.fromEntries(new URLSearchParams(body))
      }
    if (opt.calls && new RegExp(opt.calls).test(method))
      console.log('CALL', method, JSON.stringify({ ...form, token: undefined }))
    const token = (enterprise && form.token) || `xoxc-mock-${ME}`
    form.token = token
    // A form with files goes on as it is.
    const kind = req.headers()['content-type'] ?? ''
    const files = kind.includes('form-data') && body.includes('filename="')
    const real = await fetch(`${MOCK}/api/${method}${url.search}`, {
      method: 'POST',
      headers: {
        cookie: `d=xoxd-mock-${ME}`,
        authorization: `Bearer ${token}`,
        'content-type': files ? kind : 'application/x-www-form-urlencoded',
      },
      body: files
        ? req.postDataBuffer()
        : new URLSearchParams(
            Object.entries(form).map(([k, v]) => [
              k,
              typeof v === 'string' ? v : JSON.stringify(v),
            ])
          ),
    })
    let json = await real.json().catch(() => ({ ok: false }))
    if (enterprise) {
      const kind = token.includes('-org-') ? 'organization' : 'workspace'
      const refused = /restricted|not_an/.test(json.error) ? json.error : ''
      tokens.add(`${method} ${kind} ${refused}`)
    }
    const known = json.ok && !stubs[method]
    if (stubs[method])
      json = await stubs[method](json, JSON.parse(JSON.stringify(form)))
    else if (!known) json = { ok: true }
    seen[method] ??= {
      n: 0,
      known: known ? 'mock' : stubs[method] ? 'stub' : 'EMPTY',
      form: JSON.stringify(form).slice(0, 160),
    }
    seen[method].n++
    return route.fulfill({
      status: 200,
      contentType: 'application/json',
      headers: {
        'access-control-allow-origin': 'https://app.slack.com',
        'access-control-allow-credentials': 'true',
      },
      body: out(JSON.stringify(json)),
    })
  }
  if (url.hostname === 'edgeapi.slack.com') {
    const what = url.pathname.replace(/^\/cache\/[^/]+\/+/, '')
    let body = {}
    try {
      body = JSON.parse(req.postData() ?? '{}')
    } catch {}
    if (opt.calls && new RegExp(opt.calls).test(`~${what}`))
      console.log(
        'CALL',
        `~${what}`,
        JSON.stringify({ ...body, token: undefined })
      )
    body.token = (enterprise && body.token) || `xoxc-mock-${ME}`
    const place = enterprise ? url.pathname.split('/')[2] : TEAM
    if (enterprise)
      tokens.add(`~${what} ${body.token.includes('-org-')} ${place}`)
    let json = await fetch(`${MOCK}/cache/${place}/${what}`, {
      method: 'POST',
      headers: { cookie: `d=xoxd-mock-${ME}` },
      body: JSON.stringify(body),
    }).then((r) => r.json())
    const known = json.ok
    if (!known) json = stubs.edge(what, body)
    seen[`~${what}`] ??= {
      n: 0,
      known: known ? 'mock' : json.empty ? 'EMPTY' : 'stub',
      form: JSON.stringify(body).slice(0, 300),
    }
    seen[`~${what}`].n++
    return route.fulfill({
      status: 200,
      contentType: 'application/json',
      headers: {
        'access-control-allow-origin': 'https://app.slack.com',
        'access-control-allow-credentials': 'true',
      },
      body: out(JSON.stringify(json)),
    })
  }
  if (url.pathname.startsWith('/upload/')) {
    const r = await fetch(MOCK + url.pathname, {
      method: 'POST',
      headers: { 'content-type': req.headers()['content-type'] ?? '' },
      body: req.postDataBuffer(),
    })
    return route.fulfill({
      status: r.status,
      headers: { 'access-control-allow-origin': '*' },
      body: 'OK',
    })
  }
  if (/^\/(files|public)\//.test(url.pathname)) {
    return asset(url.pathname)
  }
  if (url.hostname === 'nearest-media-region.l.chime.aws')
    return route.fulfill({ json: { region: 'us-east-1' } })
  // A huddle goes on without Amazon's voice filter, but only when loading that fails.
  if (url.hostname.endsWith('chime.aws')) return route.abort()
  return route.fulfill({ status: 200, body: '' })
})
await context.routeWebSocket(/slack\.com/, (ws) => {
  const params = new URL(ws.url()).searchParams
  if (!enterprise) params.set('token', `xoxc-mock-${ME}`)
  const real = new WebSocket(`${MOCK.replace('http', 'ws')}/rtm?${params}`, {
    headers: { cookie: `d=xoxd-mock-${ME}` },
  })
  const queue = []
  real.onopen = () => {
    for (const m of queue.splice(0)) real.send(m)
  }
  real.onmessage = (m) => ws.send(out(String(m.data)))
  ws.onMessage((m) =>
    real.readyState === 1 ? real.send(String(m)) : queue.push(String(m))
  )
  ws.onClose(() => real.close())
})
const errors = new Map()
const err = (s) =>
  errors.set(s.slice(0, 260), (errors.get(s.slice(0, 260)) ?? 0) + 1)
async function open() {
  const page = await context.newPage()
  page.on(
    'console',
    (m) => ['error', 'warning'].includes(m.type()) && err(m.text())
  )
  page.on('pageerror', (e) => err(`PAGE ${e.stack ?? e.message}`))
  page.setDefaultTimeout(8000)
  await page.goto(`https://app.slack.com/client/${TEAM}/C0001GENERAL`, {
    waitUntil: 'domcontentloaded',
  })
  await page.waitForSelector('[data-qa="channel_sidebar_name_random"]', {
    timeout: 40000,
  })
  await page.waitForSelector('[data-qa="message_container"]', {
    timeout: 20000,
  })
  await page.waitForTimeout(2500)
  return page
}
async function shoot([name, steps]) {
  const page = await open()
  try {
    await steps(page)
    await page.waitForTimeout(1500)
  } catch (e) {
    console.log(name, 'FAILED', e.message.split('\n')[0])
  }
  const file = `${outDir}/${name}.png`
  await page.screenshot({ path: file })
  console.log(file)
  if (opt.css)
    console.log(JSON.stringify(await page.evaluate(css, opt.css), null, 1))
  if (opt.tree) console.log(await page.evaluate(tree, opt.tree))
  await page.close()
}
const requests = () =>
  fetch(`${MOCK}/mock/requests`, { method: 'POST' })
    .then((r) => r.json())
    .then((r) => r.requests)
// Does each act in one window, one after the other. A picture shows what an act left behind.
async function perform(file) {
  await requests()
  let page = await open()
  // With names, only those acts change in the file.
  const done =
    names.length && fs.existsSync(file)
      ? JSON.parse(fs.readFileSync(file, 'utf8'))
      : []
  const order = ['start', ...acts.map(([name]) => name)]
  // Slack's client adds these to every request.
  const always = (name) => /^(_x_.*|fp|slack_route)$/.test(name)
  const keep = async (name, starts) => {
    await page.waitForTimeout(1800)
    const seen = (await requests()).map(({ method, params }) => ({
      method,
      params: Object.fromEntries(
        Object.entries(params).filter(([name]) => !always(name))
      ),
    }))
    const once = new Map(seen.map((one) => [JSON.stringify(one), one]))
    // What a start asks anyway says nothing about the act.
    if (starts)
      for (const one of done.find((one) => one.act === 'start')?.requests ?? [])
        once.delete(JSON.stringify(one))
    const old = done.findIndex((one) => one.act === name)
    const act = { act: name, requests: [...once.values()] }
    if (old >= 0) done[old] = act
    else done.push(act)
    done.sort((a, b) => order.indexOf(a.act) - order.indexOf(b.act))
    // One line for each request, which reads well in a diff.
    const lines = done.map(
      ({ act, requests }) =>
        `{"act": "${act}", "requests": [\n${requests.map((one) => `  ${JSON.stringify(one)}`).join(',\n')}\n]}`
    )
    fs.writeFileSync(file, `[\n${lines.join(',\n')}\n]\n`)
    await page.screenshot({ path: `${outDir}/${name}.png` })
  }
  if (!names.length || names.includes('start')) await keep('start')
  for (const [name, act, before, starts] of acts) {
    if (names.length && !names.includes(name)) continue
    try {
      await before?.(page)
      await page.waitForTimeout(1500)
      await requests()
      await act(page)
      await keep(name, starts)
    } catch (e) {
      console.log(name, 'FAILED', e.message.split('\n').slice(0, 4).join(' '))
      await page.screenshot({ path: `${outDir}/${name}-failed.png` })
    }
    await page.close()
    page = await open()
  }
}
if (opt.acts) await perform(opt.acts)
// Only what differs from a plain element of the same kind.
function css(selector) {
  return [...document.querySelectorAll(selector)].slice(0, 8).map((e) => {
    const plain = document.body.appendChild(
        document.createElement(e.localName)
      ),
      base = getComputedStyle(plain),
      style = getComputedStyle(e),
      r = e.getBoundingClientRect(),
      out = {
        element: e.className,
        text: e.textContent?.slice(0, 40),
        box: [r.x, r.y, r.width, r.height].join(' '),
      }
    for (const key of style)
      if (
        style[key] !== base[key] &&
        !/^(-webkit|inline|block|perspective|transform-origin|width|height|min-|border-(block|inline|start|end)|column-rule|row-rule|caret|outline-color|text-emphasis|text-decoration-color|font-variant|text-wrap)/.test(
          key
        )
      )
        out[key] = style[key]
    plain.remove()
    return out
  })
}
function tree(selector) {
  const lines = []
  const walk = (e, depth) => {
    const r = e.getBoundingClientRect(),
      s = getComputedStyle(e),
      looks = [],
      text = [...e.childNodes]
        .filter((n) => n.nodeType === 3)
        .map((n) => n.textContent.trim())
        .join(' ')
        .trim()
    if (s.display === 'none' || s.visibility === 'hidden') return
    if (s.backgroundColor !== 'rgba(0, 0, 0, 0)')
      looks.push(`fill ${s.backgroundColor}`)
    if (parseFloat(s.borderTopWidth) || parseFloat(s.borderLeftWidth))
      looks.push(
        `border ${s.borderTopWidth} ${s.borderLeftWidth} ${s.borderTopColor}`
      )
    if (s.borderRadius !== '0px') looks.push(`radius ${s.borderRadius}`)
    if (s.boxShadow !== 'none') looks.push(`shadow ${s.boxShadow}`)
    if (text)
      looks.push(
        `"${text.slice(0, 40)}" ${s.fontSize}/${s.lineHeight} ${s.fontWeight} ${s.color}`
      )
    const box = [r.x, r.y, r.width, r.height].map((n) => +n.toFixed(1))
    const name = String(e.className?.baseVal ?? e.className).split(' ')
    // A part without a size can still have parts that show.
    if (r.width && r.height && (looks.length || e.localName === 'svg'))
      lines.push(
        `${' '.repeat(depth)}${e.dataset?.qa ?? name[0] ?? e.localName} [${box}] ${looks.join('; ')}`
      )
    if (e.localName !== 'svg')
      for (const child of e.children) walk(child, depth + 1)
  }
  for (const e of document.querySelectorAll(selector)) walk(e, 0)
  return lines.join('\n')
}
await Promise.all(
  [...Array(4)].map(async () => {
    while (jobs.length) await shoot(jobs.shift())
  })
)
if (opt.log) {
  for (const [k, v] of Object.entries(seen))
    console.log(v.known.padEnd(6), k, v.n, v.known === 'mock' ? '' : v.form)
  for (const [k, n] of errors) console.log('ERR', n, k)
}
if (tokens.size) console.log([...tokens].sort().join('\n'))
await browser.close()
