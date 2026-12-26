import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const githubEditBase = 'https://github.com/Lowband21/ferrex/edit/main/docs/';

export default defineConfig({
  site: 'https://docs.ferrexmedia.org/',
  base: '/',
  trailingSlash: 'always',
  redirects: {
    '/start/content-standards/': '/developer/documentation/',
    '/reference/existing-docs/': '/reference/',
    '/operator/unraid/': '/install/unraid/',
  },
  integrations: [
    starlight({
      title: 'Ferrex Docs',
      description:
        'Install a Ferrex server, connect your players and watch your own films and series.',
      logo: {
        src: './src/assets/ferrex-logo.svg',
        alt: 'Ferrex',
      },
      favicon: '/favicon.svg',
      social: [
        {
          icon: 'github',
          label: 'Ferrex on GitHub',
          href: 'https://github.com/Lowband21/ferrex',
        },
      ],
      editLink: {
        baseUrl: githubEditBase,
      },
      pagefind: true,
      tableOfContents: {
        minHeadingLevel: 2,
        maxHeadingLevel: 3,
      },
      customCss: ['./src/styles/ferrex.css'],
      head: [
        {
          tag: 'meta',
          attrs: {
            property: 'og:site_name',
            content: 'Ferrex Docs',
          },
        },
        {
          tag: 'meta',
          attrs: {
            name: 'theme-color',
            content: '#111827',
          },
        },
      ],
      sidebar: [
        { label: 'Overview', link: '/' },
        {
          label: 'Watch',
          items: [{ autogenerate: { directory: 'start' } }],
        },
        {
          label: 'Install a server',
          items: [{ autogenerate: { directory: 'install' } }],
        },
        {
          label: 'Manage a server',
          items: [{ autogenerate: { directory: 'operator' } }],
        },
        {
          label: 'Build and extend',
          collapsed: true,
          items: [{ autogenerate: { directory: 'developer' } }],
        },
        {
          label: 'Reference',
          collapsed: true,
          items: [{ autogenerate: { directory: 'reference' } }],
        },
        {
          label: 'Release',
          collapsed: true,
          items: [{ autogenerate: { directory: 'release' } }],
        },
      ],
    }),
  ],
});
