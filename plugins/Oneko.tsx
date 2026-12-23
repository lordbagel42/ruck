// Adds a cute cat that chases your cursor, based on oneko.js

import { definePlugin, opt } from 'taut'

const SHEET = 'https://taut.jer.app/oneko.webp'

/** The column and row of each frame in the sheet. */
const SPRITES: Record<string, [number, number][]> = {
  idle: [[3, 3]],
  alert: [[7, 3]],
  scratchSelf: [
    [5, 0],
    [6, 0],
    [7, 0],
  ],
  scratchWallN: [
    [0, 0],
    [0, 1],
  ],
  scratchWallS: [
    [7, 1],
    [6, 2],
  ],
  scratchWallE: [
    [2, 2],
    [2, 3],
  ],
  scratchWallW: [
    [4, 0],
    [4, 1],
  ],
  tired: [[3, 2]],
  sleeping: [
    [2, 0],
    [2, 1],
  ],
  N: [
    [1, 2],
    [1, 3],
  ],
  NE: [
    [0, 2],
    [0, 3],
  ],
  E: [
    [3, 0],
    [3, 1],
  ],
  SE: [
    [5, 1],
    [5, 2],
  ],
  S: [
    [6, 3],
    [7, 2],
  ],
  SW: [
    [5, 3],
    [6, 1],
  ],
  W: [
    [4, 2],
    [4, 3],
  ],
  NW: [
    [1, 0],
    [1, 1],
  ],
}

export default definePlugin({
  name: 'Oneko',
  description:
    'Adds a cute cat that chases your cursor, based on <https://github.com/adryd325/oneko.js|oneko.js>',
  authors: ['<https://adryd.com|adryd>', '<@U06UYA5GMB5|Jeremy>'],
  category: 'Fun',
  hosts: ['taut.jer.app'],
  config: {
    speed: opt.number(10, 'How far the cat runs each step, in pixels', {
      min: 1,
      max: 100,
    }),
  },

  start(taut) {
    const { speed } = taut.config
    const at = { x: 32, y: 32 }
    let sprite: [number, number] = [3, 3]
    let steps = 0
    let idleFor = 0
    let idle: string | null = null
    let idleSteps = 0

    const show = (name: string, step: number) => {
      const frames = SPRITES[name] ?? []
      const next = frames[step % frames.length]
      if (!next || next === sprite) return
      sprite = next
      taut.redraw()
    }

    const rest = () => {
      idleFor++
      // About every 20 seconds.
      if (idleFor > 10 && !idle && Math.random() < 1 / 200) {
        const { width, height } = taut.window.size()
        const choices = ['sleeping', 'scratchSelf']
        if (at.x < 32) choices.push('scratchWallW')
        if (at.y < 32) choices.push('scratchWallN')
        if (at.x > width - 32) choices.push('scratchWallE')
        if (at.y > height - 32) choices.push('scratchWallS')
        idle = choices[Math.floor(Math.random() * choices.length)] ?? null
        idleSteps = 0
      }
      if (!idle) return show('idle', 0)
      if (idle !== 'sleeping') show(idle, idleSteps)
      else if (idleSteps < 8) show('tired', 0)
      else show('sleeping', Math.floor(idleSteps / 4))
      idleSteps++
      if (idleSteps > (idle === 'sleeping' ? 192 : 9)) idle = null
    }

    const step = () => {
      const pointer = taut.window.pointer()
      const { width, height } = taut.window.size()
      const x = at.x - pointer.x
      const y = at.y - pointer.y
      const distance = Math.hypot(x, y)
      if (distance < speed || distance < 48) return rest()
      idle = null
      if (idleFor > 1) {
        // It looks up for a moment before it runs.
        idleFor = Math.min(idleFor, 7) - 1
        return show('alert', 0)
      }
      steps++
      let direction = y / distance > 0.5 ? 'N' : ''
      if (y / distance < -0.5) direction += 'S'
      if (x / distance > 0.5) direction += 'W'
      if (x / distance < -0.5) direction += 'E'
      show(direction, steps)
      const clamp = (value: number, most: number) =>
        Math.min(Math.max(16, value), most - 16)
      at.x = clamp(at.x - (x / distance) * speed, width)
      at.y = clamp(at.y - (y / distance) * speed, height)
      taut.redraw()
    }
    setInterval(step, 100)

    taut.window.overlay(() => (
      <image
        url={SHEET}
        w={32}
        h={32}
        crop={[sprite[0] * 32, sprite[1] * 32, 32, 32]}
        pixelated
        pin={{ left: Math.round(at.x - 16), top: Math.round(at.y - 16) }}
      />
    ))
  },
})
