// The FAQ, used by the page and its FAQPage JSON-LD. Answers are small HTML
// fragments (links, code, emphasis only); JSON-LD gets them as plain text.
// Every answer is sourced from README.md, the skill in core/plugins or docs/release-notes.
import { BREW_COMMAND, REQUIREMENTS } from './site';

export interface Faq {
  id: string;
  q: string;
  a: string;
}

export const FAQ: Faq[] = [
  {
    id: 'price',
    q: 'Is Pacer free?',
    a: 'Yes. Pacer is free and open source under the <a href="https://github.com/EricAndrechek/Pacer/blob/main/LICENSE">MIT license</a>. There is no paid version.',
  },
  {
    id: 'requirements',
    q: 'What do I need to run it?',
    a: `${REQUIREMENTS}, and Claude Code. One build serves every supported macOS version. On macOS 26 and newer Pacer uses the system's Liquid Glass design.`,
  },
  {
    id: 'install',
    q: 'How do I install it?',
    a: `Download the DMG, open it and drag Pacer into Applications. Or run <code>${BREW_COMMAND}</code>. The first time, press <strong>Set Up</strong>: its window has a switch for each thing Pacer would add to your Mac and to Claude Code, and nothing is added before that. Pacer lives in the menu bar.`,
  },
  {
    id: 'updates',
    q: 'How does it update?',
    a: 'By itself. When a new version ships, Pacer downloads it and installs it while you are not using Pacer. Updates download only what changed, usually a few megabytes.',
  },
  {
    id: 'data',
    q: 'Does my usage data leave my Mac?',
    a: 'Pacer reads Claude Code\'s own files on your Mac and uses your Claude Code login only to ask Anthropic for your rate limits. Crash reports and anonymous usage stats are sent, and each can be turned off: see <a href="/privacy/">Privacy</a>.',
  },
  {
    id: 'limits-source',
    q: 'Where do the rate-limit percentages come from?',
    a: 'From Anthropic. Your Claude Code sessions get them with each answer, and Pacer reads them there with a small plugin that Set Up adds. If you allow it, Pacer also asks Anthropic with your Claude Code login, every five to ten minutes, so that it knows about use elsewhere too.',
  },
  {
    id: 'ccusage',
    q: 'Why don\'t Pacer\'s numbers match ccusage?',
    a: 'Mostly on purpose. Pacer counts a streamed reply\'s finished copy, prices each request at the rate in effect when it was made, and keeps the two kinds of cache write apart. <a href="/how-pacer-counts/">How Pacer counts</a> lists each difference.',
  },
  {
    id: 'accounts',
    q: 'Does it work with more than one Claude account?',
    a: 'Yes. Every token and dollar is attributed to the account that used it, and a toolbar menu scopes the whole app to one account or all of them. Pacer follows a switch made with <a href="https://github.com/realiti4/claude-swap">claude-swap</a>, <code>/logout</code> or a <code>CLAUDE_CONFIG_DIR</code> profile.',
  },
  {
    id: 'ultra',
    q: 'I\'m on an Ultra plan. Where is my 5-hour window?',
    a: 'Ultra plans have no 5-hour limit, so Pacer shows the weekly and per-model windows only.',
  },
  {
    id: 'desktop',
    q: 'Does it count Claude Desktop?',
    a: 'Claude Desktop\'s agent-mode (Cowork) sessions count, under a "Claude Desktop (agent)" project, and on the account Desktop is signed into. Pacer does not track tools other than Claude Code and Claude Desktop.',
  },
  {
    id: 'cli',
    q: 'How do I get the pacer command?',
    a: 'A Homebrew install puts <code>pacer</code> on your PATH. With the download it is a switch in Set Up, and in Settings → Integrations → Command line. The Claude Code plugin is one too. See <a href="/cli/">For agents</a>.',
  },
  {
    id: 'notifications',
    q: 'Will it send me notifications?',
    a: 'Only if you leave that switch on in Set Up and macOS allows it. Then Pacer tells you when a limit passes 75%. You can choose other percentages for each window, and add alerts for resets and for a spending limit. They come whether or not the app is open.',
  },
  {
    id: 'anthropic',
    q: 'Is Pacer made by Anthropic?',
    a: 'No. Pacer reads data from Anthropic\'s Claude Code but is not affiliated with or endorsed by Anthropic.',
  },
  {
    id: 'forecasts',
    q: 'Where are the forecasts of Pacer 0.9?',
    a: 'Pacer 1.0 has none. Its counting was written anew as an engine in the background, and the forecasts have not been written for it yet.',
  },
  {
    id: 'remove',
    q: 'How do I remove it?',
    a: 'In Settings, switch off “Keep counting in the background” and “Open Pacer at login” (General) and the three switches of “Claude Code” (Integrations), and press Remove at “Command line”: that takes Pacer out of your login items, Claude Code\'s settings and the terminal. Then put Pacer in the Trash. <a href="https://github.com/EricAndrechek/Pacer#removing-pacer">The folders it leaves</a> are yours to delete.',
  },
  {
    id: 'problem',
    q: 'Something is wrong. Where do I report it?',
    a: 'From the app (Report a Problem) or on <a href="https://github.com/EricAndrechek/Pacer/issues">GitHub</a>.',
  },
];

/** Plain text of an answer, for JSON-LD and llms.txt. */
export const faqText = (html: string) =>
  html
    .replace(/<[^>]+>/g, '')
    .replace(/&amp;/g, '&')
    .replace(/\s+/g, ' ')
    .trim();
