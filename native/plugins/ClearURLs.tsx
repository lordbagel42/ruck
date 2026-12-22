// Strips tracking parameters from links you paste into messages (rules from ClearURLs)

import { definePlugin, type LinkRule, opt } from 'taut'

const RULES =
  'https://raw.githubusercontent.com/ClearURLs/Rules/master/data.min.json'
const WEEK = 7 * 24 * 60 * 60 * 1000

type Rules = {
  providers: Record<
    string,
    {
      urlPattern: string
      rules?: string[]
      rawRules?: string[]
      exceptions?: string[]
    }
  >
}

const literal = (text: string) => text.replace(/[.*+?^${}()|[\]\\/-]/g, '\\$&')
const wildcard = (text: string) => literal(text).replace(/\\\*/g, '.*?')

/** Reads `param` or `param@host`. */
function extraRule(rule: string): LinkRule | undefined {
  const [param, host] = rule.trim().split('@')
  if (!param) return
  const params = [wildcard(param)]
  if (!host) return { params }
  // `*.example.com` also matches example.com itself.
  const name = wildcard(host).replace(/^\.\*\?\\\./, '(.+\\.)?')
  return { params, url: `^https?://(www\\.)?${name}([:/?#]|$)` }
}

export default definePlugin({
  name: 'Clear URLs',
  description:
    'Strips tracking parameters from links you paste into messages (rules from <https://github.com/ClearURLs/Rules|ClearURLs>)',
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Message Box',
  hosts: ['raw.githubusercontent.com'],
  config: {
    extraRules: opt.list(
      [],
      'More parameters to strip: "param" or "param@host", "*" matches anything (e.g. "ref_*", "si@*.youtube.com")'
    ),
  },

  async start(taut) {
    const extra = taut.config.extraRules.flatMap(
      (rule) => extraRule(rule) ?? []
    )
    const apply = ({ providers }: Rules) =>
      taut.links.clean([
        ...Object.values(providers).map((provider) => ({
          url: provider.urlPattern,
          params: provider.rules,
          except: provider.exceptions,
          cut: provider.rawRules,
        })),
        ...extra,
      ])

    const saved = taut.storage.get<{ at: number; rules: Rules }>('rules')
    if (saved) apply(saved.rules)
    else taut.links.clean(extra)
    if (saved && Date.now() - saved.at < WEEK) return
    try {
      const answer = await taut.fetch(RULES)
      const rules = await answer.json<Rules>()
      if (!answer.ok || !rules.providers) return
      taut.storage.set('rules', { at: Date.now(), rules })
      apply(rules)
    } catch {
      // The saved rules still work.
    }
  },
})
