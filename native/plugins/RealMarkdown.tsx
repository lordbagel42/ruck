// Formats standard Markdown as you type, instead of Slack's markup

import { definePlugin } from 'taut'

// The longest are first, so that `**` is tried before `*`.
const EMPHASIS = [
  { marker: '**', slack: '*' },
  { marker: '__', slack: '*' },
  { marker: '~~', slack: '~' },
  { marker: '*', slack: '_' },
  { marker: '_', slack: '_' },
]
const ESCAPABLE = '\\`*_~[]()'

const isWord = (text = '') => /[\p{L}\p{N}]/u.test(text)
const isSpace = (text = ' ') => /\s/.test(text)

function canOpen(text: string, at: number, marker: string) {
  const before = text[at - 1]
  const after = text[at + marker.length]
  if (isSpace(after)) return false
  // A single marker next to its twin belongs to a double one.
  if (marker.length === 1 && (before === marker || after === marker))
    return false
  return marker[0] !== '_' || !isWord(before)
}

function findClose(text: string, marker: string, from: number) {
  for (
    let at = text.indexOf(marker, from);
    at !== -1;
    at = text.indexOf(marker, at + 1)
  ) {
    const after = text[at + marker.length]
    if (text[at - 1] === '\\' || isSpace(text[at - 1])) continue
    if (marker[0] === '_' && isWord(after)) continue
    // In `***x***` the last two close the bold and leave one for the italic.
    if (after === marker[0]) continue
    return at
  }
  return -1
}

/** Markdown as Slack's markup. Slack's own `<…>` parts, code and addresses stay as they are. */
function toSlack(text: string): string {
  let out = ''
  for (let at = 0; at < text.length; ) {
    const rest = text.slice(at)
    const whole = /^(?:```[\s\S]*?```|`[^`]+`|<[^>\n]*>|https?:\/\/\S+)/.exec(
      rest
    )
    if (whole) {
      out += whole[0]
      at += whole[0].length
      continue
    }
    const char = text.charAt(at)
    const next = text.charAt(at + 1)
    if (char === '\\' && next && ESCAPABLE.includes(next)) {
      // A word joiner keeps Slack from reading the marker.
      out += `\u2060${next}\u2060`
      at += 2
      continue
    }
    const link =
      /^\[([^\]\n]+)\]\(((?:https?:\/\/|mailto:)[^\s()]*(?:\([^\s()]*\)[^\s()]*)*)\)/i.exec(
        rest
      )
    if (link) {
      out += `<${link[2]}|${toSlack(link[1] ?? '')}>`
      at += link[0].length
      continue
    }
    const found = EMPHASIS.find(
      ({ marker }) => rest.startsWith(marker) && canOpen(text, at, marker)
    )
    const from = at + (found?.marker.length ?? 0)
    const end = found ? findClose(text, found.marker, from) : -1
    if (found && end !== -1) {
      out += found.slack + toSlack(text.slice(from, end)) + found.slack
      at = end + found.marker.length
      continue
    }
    // An open marker without its end is text, with all of its characters.
    const plain = found?.marker ?? char
    out += plain
    at += plain.length
  }
  return out
}

export default definePlugin({
  name: 'Real Markdown',
  description:
    "Formats standard Markdown as you type, instead of Slack's markup",
  authors: ['<@U06UYA5GMB5|Jeremy>', '<@U080A3QP42C|Rowan>'],
  category: 'Message Box',

  start(taut) {
    taut.set('composer.markdown', true)
    taut.composer.onSend(toSlack)
  },
})
