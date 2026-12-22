// Warns before you send a haiku that Orpheus would repeat in the thread

import { definePlugin, opt } from 'taut'

const DICTIONARY =
  'https://raw.githubusercontent.com/hackclub/orpheus-bot/aece7f5fcc873b8e71ecccfa5216849fafd959e1/app/lib/haiku_check/syllable_counts.txt'
/** How long after a failed download to try it again. */
const RETRY_AFTER = 10 * 60_000
const ORPHEUS = 'UM1L1C38X'
/** where Orpheus skips haikus, or firehose deletes her replies */
const SKIPPED_CHANNELS = [
  'C09MATKQM8C', // flavortown-help
  'CNMU9L92Q', // confessions
  'C0188CY57PZ', // meta
  'C07TM4C0AQ5', // help
  'C0B3NSM2CMP', // phantom-bulletin
  'C085UEFDW6R', // community-logs
  'C0AP0NMSP3P', // stardance-help
  'CN523HLKW', // hcb
  'C0ANGHXK0KH', // prometheus-public
]

export default definePlugin({
  name: 'Haiku Warning',
  description:
    'Warns before you send a haiku that Orpheus would repeat in the thread',
  authors: ['<@U09KKMHLS15|Izie>', '<@U06UYA5GMB5|Jeremy>'],
  category: 'Message Box',
  hackClubOnly: true,
  hosts: ['raw.githubusercontent.com'],
  slack: ['channels/membership'],
  config: {
    warning: opt.choice('banner', 'How to warn you about a haiku', [
      { value: 'banner', label: 'A banner as you type' },
      { value: 'popup', label: 'A pop-up when you send' },
      { value: 'both', label: 'Both' },
    ]),
    bannerDelay: opt.number(
      250,
      'How long before the banner shows, in milliseconds',
      { min: 0, max: 2000 }
    ),
    requireDoubleSend: opt(
      false,
      'When just the banner is shown, require a second send to actually send the haiku'
    ),
    anyChannel: opt(
      false,
      "Warn even if Orpheus doesn't respond in this channel"
    ),
  },

  start(taut) {
    const { warning, bannerDelay, requireDoubleSend, anyChannel } = taut.config
    const doubleSend = requireDoubleSend && warning === 'banner'

    let dictionary = ''
    let loading = false
    let retryAt = 0
    const loadDictionary = async () => {
      if (loading || Date.now() < retryAt) return
      loading = true
      try {
        const answer = await taut.fetch(DICTIONARY)
        const text = await answer.text()
        if (!answer.ok || text.length < 1_000_000) throw new Error('incomplete')
        dictionary = text
        checked = null
        taut.redraw()
      } catch {
        retryAt = Date.now() + RETRY_AFTER
      }
      loading = false
    }

    /** Private channels and whether Orpheus is in them. She joins public ones to reply. */
    const joined = new Map<string, boolean>()
    const hasOrpheus = (id: string) => {
      const kind = taut.channels.get(id)?.kind
      if (kind !== 'private') return kind === 'public'
      if (!joined.has(id)) {
        joined.set(id, false)
        taut
          .slack<{ members?: string[] }>('channels/membership', {
            channel: id,
            users: [ORPHEUS],
            as_admin: false,
          })
          .then(({ members }) => {
            joined.set(id, !!members?.includes(ORPHEUS))
            checked = null
            taut.redraw()
          })
          .catch(() => {})
      }
      return !!joined.get(id)
    }

    const find = (text: string, channel?: string) => {
      // Orpheus skips messages this long.
      if (!channel || SKIPPED_CHANNELS.includes(channel) || text.length >= 600)
        return null
      if ([...text].length >= 300) return null
      const rough = words(text).reduce((n, it) => n + estimateSyllables(it), 0)
      if (rough < 11 || rough > 25) return null
      if (!anyChannel && !hasOrpheus(channel)) return null
      if (!dictionary) {
        loadDictionary()
        return null
      }
      return findHaiku(text, dictionary)
    }

    /** The last text a banner was drawn for, because a draw is not always a change. */
    let checked: { key: string; haiku: boolean; settled: boolean } | null = null
    let held = ''

    if (warning !== 'popup')
      taut.composer.banner(({ channel, thread }, text) => {
        const key = `${channel}/${thread}/${text}`
        if (checked?.key !== key) {
          const mine = { key, haiku: !!find(text, channel), settled: false }
          checked = mine
          // A longer message passes through a haiku as it is typed.
          if (mine.haiku)
            setTimeout(() => {
              mine.settled = true
              if (checked === mine) taut.redraw()
            }, bannerDelay)
        }
        const isHeld = held === key.trimEnd()
        if (!checked.haiku || !(checked.settled || isHeld)) return
        return (
          <row
            w="full"
            gap={8}
            px={12}
            py={6}
            align="center"
            radius={8}
            fill="#dea70033"
          >
            <emoji name="orpheus-woah" size={16} />
            <text size={13} grow={1} shrink wrap>
              Orpheus may repeat this haiku in the thread
              {doubleSend &&
                (isHeld
                  ? ', so send again to send it'
                  : ', so send twice to send it')}
            </text>
          </row>
        )
      })

    if (warning !== 'banner' || requireDoubleSend)
      taut.composer.onSend((text, { channel, thread }) => {
        const haiku = find(text, channel)
        if (!haiku) return
        if (doubleSend) {
          const key = `${channel}/${thread}/${text}`
          if (held === key) {
            held = ''
            return
          }
          held = key
          taut.redraw()
          return false
        }
        return {
          title: 'Found a haiku in your message!',
          text: `If Orpheus is in this channel, she'll repeat it in the thread, where you can't delete it.\n\n${haiku.map((line) => `> ${line}`).join('\n')}\n\n/disable-haiku stops Orpheus from repeating your haikus.`,
          ok: 'Send anyway',
        }
      })
  },
})

// Orpheus's haiku check (hackclub/orpheus-bot app/lib/haiku_check)

const words = (text: string) => text.trim().split(/\s+/)

const SUB_SYLLABLES = words(`
  cial tia cius cious uiet gious geous priest giu dge ion iou sia$ .che$ .ched$
  .abe$ .ace$ .ade$ .age$ .aged$ .ake$ .ale$ .aled$ .ales$ .ane$ .ame$ .ape$
  .are$ .ase$ .ashed$ .asque$ .ate$ .ave$ .azed$ .awe$ .aze$ .aped$ .athe$
  .athes$ .ece$ .ese$ .esque$ .esques$ .eze$ .gue$ .ibe$ .ice$ .ide$ .ife$ .ike$
  .ile$ .ime$ .ine$ .ipe$ .iped$ .ire$ .ise$ .ished$ .ite$ .ive$ .ize$ .obe$
  .ode$ .oke$ .ole$ .ome$ .one$ .ope$ .oque$ .ore$ .ose$ .osque$ .osques$ .ote$
  .ove$ .pped$ .sse$ .ssed$ .ste$ .ube$ .uce$ .ude$ .uge$ .uke$ .ule$ .ules$
  .uled$ .ume$ .une$ .upe$ .ure$ .use$ .ushed$ .ute$ .ved$ .we$ .wes$ .wed$
  .yse$ .yze$ .rse$ .red$ .rce$ .rde$ .ily$ .ely$ .des$ .gged$ .kes$ .ced$ .ked$
  .med$ .mes$ .ned$ .[sz]ed$ .nce$ .rles$ .nes$ .pes$ .tes$ .res$ .ves$ ere$
`).map((pattern) => new RegExp(pattern))

const ADD_SYLLABLES = words(`
  ia riet dien ien iet iu iest io ii ily .oala$ .iara$ .ying$ .earest .arer
  .aress .eate$ .eation$ [aeiouym]bl$ [aeiou]{3} ^mc ism ^mc asm ([^aeiouy])1l$
  [^l]lien ^coa[dglx]. [^gq]ua[^auieo] dnt$
`).map((pattern) => new RegExp(pattern))

const SMALL = words(`
  zero one two three four five six seven eight nine ten eleven twelve thirteen
  fourteen fifteen sixteen seventeen eighteen nineteen
`)

const TENS = [
  '',
  '',
  ...words(`
    twenty thirty forty fifty sixty seventy eighty ninety
  `),
]

const LOTS = [
  '',
  ...words(`
    thousand million billion trillion quadrillion quintillion sextillion
    septillion octillion nonillion decillion undecillion duodecillion tredecillion
    quattuordecillion quindecillion sexdecillion septendecillion octodecillion
    novemdecillion vigintillion unvigintillion duovigintillion trevigintillion
    quattuortillion quinvigintillion sexvigintillion septenvigintillion
    octovigintillion novemvigintillion trigintillion untrigintillion
    duotrigintillion trestrigintillion quattuortrigintillion quintrigintillion
    sextrigintillion septentrigintillion octotrigintillion novemtrigintillion
    quadragintillion unquadragintillion duoquadragintillion trequadragintillion
    quattuorquadragintillion quinquadragintillion sesquadragintillion
    septenquadragintillion octoquadragintillion novenquadragintillion
    quinquagintillion
  `),
]

function underThousand(value: number): string {
  if (value < 20) return SMALL[value] ?? ''
  if (value < 100) {
    const remainder = value % 10
    return `${TENS[Math.floor(value / 10)]}${remainder ? `-${SMALL[remainder]}` : ''}`
  }
  const remainder = value % 100
  return `${SMALL[Math.floor(value / 100)]} hundred${remainder ? ` and ${underThousand(remainder)}` : ''}`
}

/** matches Integer#humanize from humanize 3.1.0, which Orpheus uses */
function humanizeInteger(digits: string): string {
  let value = BigInt(digits)
  if (value === 0n) return 'zero'

  let iteration = 0
  let useAnd = false
  const parts: string[] = []
  while (value !== 0n) {
    const remainder = Number(value % 1000n)
    value /= 1000n
    if (remainder !== 0) {
      if (iteration === 0 && remainder < 100) useAnd = true
      else if (LOTS[iteration]) {
        parts.push(
          `${LOTS[iteration]}${parts.length ? (useAnd ? ' and' : ',') : ''}`
        )
      }
      parts.push(underThousand(remainder))
    }
    iteration++
  }
  return parts.reverse().join(' ')
}

function estimateSyllables(word: string): number {
  if (!word) return 0
  word = word.toLowerCase()
  let syllables = word.split(/[^aeiouy]+/).filter(Boolean).length
  for (const pattern of SUB_SYLLABLES) {
    if (pattern.test(word)) syllables--
  }
  for (const pattern of ADD_SYLLABLES) {
    if (pattern.test(word)) syllables++
  }
  return Math.max(1, syllables)
}

function findHaiku(
  input: string,
  dictionary: string
): [string, string, string] | null {
  // ruby's `\s` is ascii-only, js's also matches unicode spaces
  let text = input.toLowerCase().replace(/[^a-zA-Z0-9 \t\n\v\f\r.$]/g, '')
  text = text.replace(/\$/g, 'dollar ').replace(/\bise\b/g, 'ize')
  text = text.replace(/\d+/g, humanizeInteger)

  const lines: [string[], string[], string[]] = [[], [], []]
  const targets = [5, 7, 5] as const
  let line = 0
  let count = 0
  for (const word of text.split(/[ \t\n\v\f\r]+/).filter(Boolean)) {
    const syllables =
      dictionaryLookup(dictionary, word) ?? estimateSyllables(word)
    const target = targets[line]
    if (target === undefined || count + syllables > target) return null
    lines[line]?.push(word)
    count += syllables
    if (count === target) {
      line++
      count = 0
    }
  }

  return line === 3
    ? [lines[0].join(' '), lines[1].join(' '), lines[2].join(' ')]
    : null
}

/** binary search to skip building a 134k-entry Map, needs the dictionary sorted */
function dictionaryLookup(
  dictionary: string,
  word: string
): number | undefined {
  let low = 0
  let high = dictionary.length
  while (low < high) {
    const middle = low + Math.floor((high - low) / 2)
    const lineStart =
      middle === 0 ? 0 : dictionary.lastIndexOf('\n', middle - 1) + 1
    let lineEnd = dictionary.indexOf('\n', lineStart)
    if (lineEnd === -1) lineEnd = dictionary.length
    const separator = dictionary.lastIndexOf(' ', lineEnd - 1)
    const candidate = dictionary.slice(lineStart, separator)
    if (candidate === word)
      return Number(dictionary.slice(separator + 1, lineEnd))
    if (candidate < word) low = lineEnd + 1
    else high = lineStart
  }
  return undefined
}
