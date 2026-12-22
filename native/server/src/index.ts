import { type NeonQueryFunction, neon } from '@neondatabase/serverless'

/**
 * Taut's own server: the log of the app, bug reports and updates. The shapes of the JSON are in
 * `crates/slack/src/trace.rs`.
 */

const UUID = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/
const PLATFORM = /^[a-z0-9]+-[a-z0-9_]+$/
const KINDS = ['request', 'problem', 'page', 'error', 'measure']
const MOST_JSON = 2 << 20
const MOST_PICTURE = 10 << 20
const MOST_ENTRIES = 2000
/** The most agents that reports start in a day, so that a fault does not start hundreds. */
const MOST_AGENTS = 20

/** A request that the server does not take. */
class Refused extends Error {
  constructor(
    readonly status: number,
    message: string
  ) {
    super(message)
  }
}

type Json = Record<string, unknown>

function check(holds: unknown, what: string): asserts holds {
  if (!holds) throw new Refused(400, `wrong ${what}`)
}

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value)

/** Reads a body of any length up to a limit. */
async function read(request: Request, most: number): Promise<Uint8Array> {
  const parts: Uint8Array[] = []
  let size = 0
  for await (const part of request.body ?? []) {
    size += part.byteLength
    if (size > most) throw new Refused(413, 'too large')
    parts.push(part)
  }
  const whole = new Uint8Array(size)
  let at = 0
  for (const part of parts) {
    whole.set(part, at)
    at += part.byteLength
  }
  return whole
}

async function readJson(request: Request): Promise<Json> {
  const text = new TextDecoder().decode(await read(request, MOST_JSON))
  let value: unknown
  try {
    // Postgres takes no zero character in JSON.
    value = JSON.parse(text.replaceAll('\\u0000', ''))
  } catch {
    throw new Refused(400, 'not JSON')
  }
  check(isObject(value) && value.v === 1, 'version')
  return value
}

/** The app that sends and what happened in it, ready for the database. */
function rows(source: unknown, entries: unknown) {
  check(isObject(source), 'source')
  const { app, version, platform, session } = source
  for (const word of [app, version, platform])
    check(typeof word === 'string' && word.length <= 60, 'source')
  check(typeof session === 'string' && UUID.test(session), 'session')
  check(Array.isArray(entries) && entries.length <= MOST_ENTRIES, 'entries')
  for (const entry of entries as unknown[]) {
    check(isObject(entry), 'entry')
    check(Number.isSafeInteger(entry.seq), 'entry number')
    check(Number.isSafeInteger(entry.at), 'entry time')
    check(KINDS.includes(entry.kind as string), 'entry kind')
  }
  return { app, version, platform, session, entries: JSON.stringify(entries) }
}

/** Keeps entries. One that came before, in the log or in a report, stays as it is. */
function keep(
  sql: NeonQueryFunction<false, false>,
  { app, version, platform, session, entries }: ReturnType<typeof rows>
) {
  return [
    sql`insert into sessions (id, app, version, platform)
      values (${session}, ${app}, ${version}, ${platform})
      on conflict (id) do update set last_seen = now()
      returning first_seen = last_seen as fresh`,
    sql`insert into entries (session, seq, at, kind, data)
      select ${session}, (e->>'seq')::bigint, to_timestamp((e->>'at')::bigint / 1000.0),
        e->>'kind', e - 'seq' - 'at' - 'kind'
      from jsonb_array_elements(${entries}::jsonb) e
      on conflict do nothing`,
  ]
}

/** Forgets entries after 30 days, but not the ones of a report. */
async function forget(sql: NeonQueryFunction<false, false>) {
  await sql.transaction([
    sql`delete from entries e where at < now() - interval '30 days' and not exists (
      select from reports r where r.session = e.session and e.at between r.since and r.until)`,
    sql`delete from sessions s where last_seen < now() - interval '30 days'
      and not exists (select from reports r where r.session = s.id)`,
  ])
}

async function log(
  request: Request,
  env: Env,
  ctx: ExecutionContext
): Promise<Response> {
  const body = await readJson(request)
  const all = rows(body.source, body.entries)
  const sql = neon(env.DATABASE_URL)
  const [session] = await sql.transaction(keep(sql, all))
  // Each start of the app is a good moment. The account has no free timer for this.
  if (session?.[0]?.fresh) ctx.waitUntil(forget(sql))
  return new Response(null, { status: 204 })
}

const sha256 = (text: string) =>
  crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))

/**
 * Tells Amp of a report, so that an agent looks into it. Anybody can send a report, and an agent
 * has secrets, so this is only for devices in `reporters`. Amp gets the ID and nothing else.
 */
async function call(
  id: string,
  sql: NeonQueryFunction<false, false>,
  env: Env
) {
  const [called] = await sql`update reports set called = now()
    where id = ${id} and called is null and reporter in (select reporter from reporters)
      and (select count(*) from reports where called > now() - interval '1 day') < ${MOST_AGENTS}
    returning id`
  if (!called) return
  let failed = ''
  for (const wait of [0, 1000, 4000]) {
    await scheduler.wait(wait)
    try {
      const answer = await fetch(env.AMP_WEBHOOK, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Idempotency-Key': id },
        body: JSON.stringify({ report: id }),
        signal: AbortSignal.timeout(5000),
      })
      if (answer.ok) return
      failed = String(answer.status)
    } catch (error) {
      // Its message can hold the address of the webhook, which is a secret.
      failed = error instanceof Error ? error.name : 'unknown'
    }
  }
  // The same report can come again and then has another chance.
  await sql`update reports set called = null where id = ${id}`
  console.error(JSON.stringify({ report: id, webhook: failed }))
}

async function report(
  request: Request,
  env: Env,
  ctx: ExecutionContext
): Promise<Response> {
  const body = await readJson(request)
  const { id, description, page, element, screenshot, context } = body
  const snapshot = body.snapshot ?? null
  check(typeof id === 'string' && UUID.test(id), 'id')
  check(
    typeof description === 'string' && description.length <= 8000,
    'description'
  )
  check(isObject(page), 'page')
  check(element === null || isObject(element), 'element')
  check(snapshot === null || isObject(snapshot), 'snapshot')
  check(typeof screenshot === 'boolean', 'screenshot')
  check(isObject(context), 'context')
  const { from, to, cut, entries } = context
  check(Number.isSafeInteger(from) && Number.isSafeInteger(to), 'time')
  check(typeof cut === 'boolean', 'context')
  const all = rows(body.source, entries)
  const key = request.headers.get('Taut-Key')
  const reporter = key && new Uint8Array(await sha256(key)).toHex()
  const sql = neon(env.DATABASE_URL)
  await sql.transaction([
    ...keep(sql, all),
    sql`insert into reports
        (id, session, description, page, element, screenshot, since, until, cut, reporter,
          snapshot)
      values (${id}, ${all.session}, ${description}, ${JSON.stringify(page)}::jsonb,
        ${element === null ? null : JSON.stringify(element)}::jsonb, ${screenshot},
        to_timestamp(${from}::bigint / 1000.0), to_timestamp(${to}::bigint / 1000.0), ${cut},
        ${reporter || null}, ${snapshot && JSON.stringify(snapshot)}::jsonb)
      on conflict do nothing`,
  ])
  ctx.waitUntil(call(id, sql, env))
  return Response.json({ id }, { status: 202 })
}

const picture = (id: string) => `screenshots/${id}.png`

async function screenshot(id: string, request: Request, env: Env) {
  const png = await read(request, MOST_PICTURE)
  const sign = [0x89, 0x50, 0x4e, 0x47]
  check(
    sign.every((byte, at) => png[at] === byte),
    'picture'
  )
  await env.FILES.put(picture(id), png, {
    httpMetadata: { contentType: 'image/png' },
    // A report that is there already keeps its picture.
    onlyIf: { etagDoesNotMatch: '*' },
  })
  return new Response(null, { status: 204 })
}

async function isAdmin(request: Request, env: Env): Promise<boolean> {
  const given = request.headers.get('Authorization') ?? ''
  const [a, b] = await Promise.all([
    sha256(given),
    sha256(`Bearer ${env.ADMIN_KEY}`),
  ])
  return crypto.subtle.timingSafeEqual(a, b)
}

/** A report with what happened before it, for the person or the agent that looks into it. */
async function readReport(id: string, env: Env): Promise<Response> {
  const sql = neon(env.DATABASE_URL)
  const found = await sql`
    select r.*, s.app, s.version, s.platform, (
      select coalesce(jsonb_agg(e.data || jsonb_build_object(
        'seq', e.seq, 'at', e.at, 'kind', e.kind) order by e.seq), '[]')
      from entries e
      where e.session = r.session and e.at between r.since and r.until
    ) as entries
    from reports r join sessions s on s.id = r.session where r.id = ${id}`
  return found[0]
    ? Response.json(found[0])
    : new Response(null, { status: 404 })
}

async function file(key: string, env: Env, lasting: boolean) {
  const found = await env.FILES.get(key)
  if (!found) return null
  const headers = new Headers({
    ETag: found.httpEtag,
    'Cache-Control': lasting
      ? 'public, max-age=31536000, immutable'
      : 'no-store',
  })
  found.writeHttpMetadata(headers)
  headers.set('Content-Length', String(found.size))
  return new Response(found.body, { headers })
}

async function answer(
  request: Request,
  env: Env,
  ctx: ExecutionContext
): Promise<Response> {
  const [, first, second, third, fourth, ...more] = new URL(
    request.url
  ).pathname.split('/')
  const reads = request.method === 'GET'
  if (more.length === 0 && reads && !fourth) {
    // `latest/{platform}.json` in the bucket names the newest build.
    if (first === 'update' && second && PLATFORM.test(second) && !third)
      return (
        (await file(`latest/${second}.json`, env, false)) ??
        new Response(null, { status: 204 })
      )
    if (first === 'builds' && second && !third)
      return (
        (await file(`builds/${second}`, env, true)) ??
        new Response(null, { status: 404 })
      )
  }
  if (first !== 'v1' || more.length > 0) throw new Refused(404, 'not found')
  if (reads) {
    if (!(await isAdmin(request, env))) throw new Refused(401, 'not allowed')
    if (second !== 'reports' || !third || !UUID.test(third))
      throw new Refused(404, 'not found')
    if (!fourth) return readReport(third, env)
    if (fourth === 'screenshot')
      return (
        (await file(picture(third), env, false)) ??
        new Response(null, { status: 404 })
      )
    throw new Refused(404, 'not found')
  }
  const { success } = await env.LIMIT.limit({
    key: request.headers.get('CF-Connecting-IP') ?? '',
  })
  if (!success) throw new Refused(429, 'too many requests')
  if (request.method === 'POST' && !third) {
    if (second === 'log') return log(request, env, ctx)
    if (second === 'reports') return report(request, env, ctx)
  }
  if (
    request.method === 'PUT' &&
    second === 'reports' &&
    third &&
    UUID.test(third) &&
    fourth === 'screenshot'
  )
    return screenshot(third, request, env)
  throw new Refused(404, 'not found')
}

export default {
  async fetch(request, env, ctx) {
    try {
      return await answer(request, env, ctx)
    } catch (error) {
      if (error instanceof Refused)
        return Response.json({ error: error.message }, { status: error.status })
      console.error(JSON.stringify({ failed: String(error) }))
      return Response.json({ error: 'failed' }, { status: 500 })
    }
  },
} satisfies ExportedHandler<Env>
