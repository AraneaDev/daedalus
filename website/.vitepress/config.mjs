import { readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

import { defineDocs } from '../kit/define-docs.mjs'

const repository = 'https://github.com/AraneaDev/daedalus'

export default defineDocs({
  nav: [
    { text: 'Guide', link: '/guide/getting-started' },
    { text: 'Reference', link: '/reference/actions' },
    { text: 'Download', link: `${repository}/releases/latest` },
  ],
  config: {
    // The kit links to a branch named main, and this repository has master.
    themeConfig: { editLink: { pattern: `${repository}/edit/master/docs/:path`, text: 'Edit this page on GitHub' } },
    buildEnd({ outDir }) {
      for (const name of readdirSync(outDir, { recursive: true }).filter(file => file.endsWith('.md'))) {
        const file = join(outDir, name)
        const page = readFileSync(file, 'utf8')
        writeFileSync(file, page.replaceAll('https://raw.githubusercontent.com/AraneaDev/daedalus/main/', 'https://raw.githubusercontent.com/AraneaDev/daedalus/master/')
          .replaceAll(`${repository}/blob/main/`, `${repository}/blob/master/`))
      }
    },
  },
})
