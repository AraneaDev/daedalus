import { defineConfig } from 'vitepress'

const repository = 'https://github.com/AraneaDev/daedalus'
const releases = `${repository}/releases/latest`
const base = (process.env.PAGES_BASE_PATH || '/').replace(/([^/])$/, '$1/')

const card = 'https://daedalus.aranea.dev/og-image.png'
const cardAlt = "Daedalus — A workspace for each Git branch"

export default defineConfig({
  srcExclude: ['superpowers/**'],
  title: 'Daedalus',
  appearance: 'dark',
  description: 'A workbench for coding agents, development services, and tests.',
  base,
  head: [
    ['meta', { property: 'og:image', content: card }],
    ['meta', { property: 'og:image:alt', content: cardAlt }],
    ['meta', { property: 'og:image:width', content: '1200' }],
    ['meta', { property: 'og:image:height', content: '630' }],
    ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
    ['meta', { name: 'twitter:image', content: card }],
    ['meta', { name: 'twitter:image:alt', content: cardAlt }],
    ['link', { rel: 'icon', type: 'image/svg+xml', href: `${base}mark.svg` }],
  ],
  markdown: {
    theme: { light: 'github-light', dark: 'github-dark-default' },
    config(md) {
      const renderImage = md.renderer.rules.image!
      md.renderer.rules.image = (tokens, index, options, env, renderer) => {
        const image = renderImage(tokens, index, options, env, renderer)
        const src = tokens[index].attrGet('src') ?? ''
        if (!/^(?:\.\.?\/)*screenshots\/[^/]+\.png$/.test(src)) return image
        return `<button type="button" class="screenshot-trigger" aria-haspopup="dialog">${image}</button>`
      }
    },
  },
  themeConfig: {
    logo: '/mark.svg',
    nav: [
      { text: 'Guide', link: '/guide/getting-started' },
      { text: 'Reference', link: '/reference/actions' },
      { text: 'Download', link: releases },
    ],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Install and get started', link: '/guide/getting-started' },
          { text: 'Desktop updates', link: '/guide/updates' },
          { text: 'Workspaces and terminals', link: '/guide/workspaces' },
          { text: 'Widgets and sharing', link: '/guide/widgets' },
          { text: 'Agent coordination', link: '/guide/agent-coordination' },
          { text: 'Agent manual', link: '/guide/agent-manual' },
          { text: 'Browser workbench', link: '/guide/browser' },
          { text: 'Remote daemon', link: '/guide/remote' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'CLI and HTTP', link: '/reference/cli' },
          { text: 'Typed actions', link: '/reference/actions' },
          { text: 'Client-local approvals', link: '/reference/client-local' },
          { text: 'Keyboard shortcuts', link: '/reference/shortcuts' },
          { text: 'Runtime behavior', link: '/reference/runtime' },
          { text: 'Development', link: '/reference/development' },
        ],
      },
    ],
    search: { provider: 'local' },
    socialLinks: [{ icon: 'github', link: repository }],
    editLink: { pattern: `${repository}/edit/master/docs/:path` },
    footer: {
      message: 'Built by <a href="https://tim-schipper.nl/en">Tim Schipper</a> and released as open source under <a href="https://aranea.dev">aranea.dev</a>.',
      copyright: '<a href="https://aranea.dev/tools/daedalus">Daedalus on aranea.dev</a> · Released under the MIT license.',
    },
  },
})
