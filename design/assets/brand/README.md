# Ferrex logo

The Crossfade wordmark includes the F. Use the initial on its own for square spaces. All four SVGs have transparent backgrounds and need no fonts or scripts.

| Artwork | On light backgrounds | On dark backgrounds | Example size |
| --- | --- | --- | --- |
| Wordmark | [ferrex.svg](ferrex.svg) | [ferrex-dark.svg](ferrex-dark.svg) | 282 × 72 in the README |
| Initial | [ferrex-mark.svg](ferrex-mark.svg) | [ferrex-mark-dark.svg](ferrex-mark-dark.svg) | 24 × 24 |

The [favicon](../../../docs/public/favicon.svg) uses a 16-pixel grid and switches colors with the browser theme.

## Website header

Serve the SVGs from the same directory. This example follows the system theme and reserves the logo’s space while the image loads.

```html
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="ferrex-dark.svg">
  <img src="ferrex.svg" alt="Ferrex" width="141" height="36">
</picture>
```

If the site has its own theme switch, select the file that matches the header background. Use `alt=""` if adjacent text in the same link already names Ferrex.

See the [trademark policy](../../../.github/TRADEMARKS.md) for use of the name and artwork.
