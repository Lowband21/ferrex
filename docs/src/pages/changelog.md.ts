import { changelog } from '../../scripts/changelog.mjs';

export function GET() {
  return new Response(changelog(), {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
}
