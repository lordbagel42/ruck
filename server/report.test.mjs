import assert from 'node:assert/strict'
import { createHash, randomUUID } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { PGlite } from '@electric-sql/pglite'
import { build } from 'esbuild'
import { convertV4MiniflareOptions, Miniflare, Response } from 'miniflare'

// Answer Neon's HTTP queries with a local Postgres, including the report transaction.
async function neon(db, body) {
  async function run(client, { query, params }) {
    const { rows, fields } = await client.query(query, params, {
      rowMode: 'array',
      // Neon already sent booleans and JSONB as Postgres text.
      serializers: { 16: String, 3802: String },
    })
    return { rows, fields }
  }
  if (!body.queries) return run(db, body)
  return db.transaction(async (tx) => {
    const results = []
    for (const query of body.queries) results.push(await run(tx, query))
    return { results }
  })
}

test('only a trusted report wakes the Capy Captain, with its ID and description', async (t) => {
  const db = new PGlite()
  t.after(() => db.close())
  await db.exec(await readFile('schema.sql', 'utf8'))
  const key = randomUUID()
  await db.query('insert into reporters (reporter) values ($1)', [
    createHash('sha256').update(key).digest('hex'),
  ])

  // Drain waitUntil before asserting on delivery and the database claim.
  const bundle = await build({
    stdin: {
      resolveDir: process.cwd(),
      contents: `
        import worker from './src/index.ts'
        export default {
          async fetch(request, env) {
            const pending = []
            const response = await worker.fetch(request, env, {
              waitUntil: task => pending.push(task)
            })
            await Promise.all(pending)
            return response
          }
        }`,
    },
    bundle: true,
    format: 'esm',
    loader: { '.sql': 'text' },
    write: false,
  })
  const captain = `jam_${randomUUID().replaceAll('-', '')}`
  const url = `https://api.capy.ai/api/v1/threads/${captain}/message`
  const capyKey = randomUUID()
  const calls = []
  let failing = false
  const mf = new Miniflare(
    convertV4MiniflareOptions({
      modules: true,
      script: bundle.outputFiles[0].text,
      compatibilityDate: '2026-12-15',
      r2Buckets: ['FILES'],
      ratelimits: {
        LIMIT: { namespace_id: '1', simple: { limit: 60, period: 60 } },
      },
      bindings: {
        DATABASE_URL: 'postgres://test:test@db.invalid/test',
        AGENTS: true,
        CAPY_API_KEY: capyKey,
        CAPY_CAPTAIN_THREAD: captain,
      },
      async outboundService(request) {
        const body = await request.json()
        if (new URL(request.url).pathname === '/sql')
          return Response.json(await neon(db, body))
        calls.push({
          url: request.url,
          method: request.method,
          headers: request.headers,
          body,
        })
        if (calls.length === 1)
          return Response.redirect('https://elsewhere.invalid/', 307)
        return new Response(null, { status: failing ? 503 : 202 })
      },
    })
  )
  t.after(() => mf.dispose())
  async function submit(id, sender) {
    const response = await mf.dispatchFetch(
      'https://local.invalid/v1/reports',
      {
        method: 'POST',
        headers: sender ? { 'Taut-Key': sender } : {},
        body: JSON.stringify({
          v: 1,
          id,
          description: 'private text',
          page: {},
          element: null,
          screenshot: false,
          context: { from: 1, to: 2, cut: false, entries: [] },
          source: {
            app: 'test',
            version: '1',
            platform: 'test',
            session: randomUUID(),
          },
        }),
      }
    )
    assert.equal(response.status, 202)
    assert.deepEqual(await response.json(), { id })
  }

  await submit(randomUUID())
  await submit(randomUUID(), randomUUID())
  assert.equal(calls.length, 0)
  const id = randomUUID()
  failing = true
  await submit(id, key)
  assert.equal(calls.length, 3)
  failing = false
  await submit(id, randomUUID())
  assert.equal(calls.length, 3)
  await submit(id, key)
  await submit(id, key)
  assert.equal(calls.length, 4)
  for (const call of calls) {
    assert.equal(call.url, url)
    assert.equal(call.method, 'POST')
    assert.equal(call.headers.get('Authorization'), `Bearer ${capyKey}`)
    assert.equal(call.headers.get('Content-Type'), 'application/json')
    assert.equal(call.headers.has('Taut-Key'), false)
    assert.equal(call.headers.has('X-Webhook-Secret'), false)
    assert.equal(call.headers.has('Idempotency-Key'), false)
    assert.equal(call.body.clientKey, id)
    assert.equal(call.body.delivery, 'queue')
    assert.ok(call.body.text.includes(id))
    assert.ok(call.body.text.includes('private text'))
    assert.ok(call.body.text.includes('App: test 1 (test)'))
    assert.ok(call.body.text.includes(`scripts/ruck report ${id}`))
  }
  const { rows } = await db.query('select id from reports where called is null')
  assert.equal(rows.length, 2)
})
