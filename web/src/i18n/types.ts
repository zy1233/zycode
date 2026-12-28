export type Level = 'stable' | 'beta' | 'alpha';

export type PackageId = 'core' | 'harness' | 'cli' | 'zypi' | 'vscode' | 'webAccess' | 'goalX' | 'workflows' | 'mcp' | 'codemode' | 'computerUse' | 'chatGateway' | 'desktop' | 'daemon' | 'piRust';
export type PrincipleId = 'contract' | 'protocol' | 'noClient' | 'permission' | 'trust' | 'models';
export type EventId =
  | 'agentStart'
  | 'turnStart'
  | 'userMsg'
  | 'asstStart'
  | 'update'
  | 'asstEnd'
  | 'toolStart'
  | 'toolEnd'
  | 'toolResult'
  | 'turnEnd'
  | 'agentEnd';
export type RuleId = 'parallel' | 'terminate' | 'noRaise' | 'usage';
export type LayerId = 'zypi' | 'editors' | 'cli' | 'harness' | 'core' | 'models' | 'extensions';
export type FeatureId = 'tools' | 'sessions' | 'headless' | 'context' | 'extensions' | 'sandbox' | 'limits' | 'thinking';
export type WhereId = 'pypi' | 'releases' | 'marketplace' | 'openVsx' | 'direct' | 'crates';
export type TabId = 'tui' | 'vscode' | 'zed' | 'headless' | 'python';
export type DesktopPlatformId = 'macos' | 'windows' | 'linux';
export type FooterLinkId =
  | 'github'
  | 'blog'
  | 'releases'
  | 'changelog'
  | 'issues'
  | 'design'
  | 'tuiGuide'
  | 'windows'
  | 'benchmark'
  | 'acp'
  | 'pi';

export interface Item {
  title: string;
  body: string;
}

export interface TabText {
  label: string;
  heading: string;
  codeLabel: string;
  code: string;
  notes: string[];
}

/**
 * All text of the site for one language. The English file and the Chinese file
 * must both satisfy this type, so a missing string fails the build.
 *
 * Inline markup in a string: `code` becomes <code>, **text** becomes <strong>.
 */
export interface Messages {
  /** Value of the lang attribute of <html>. */
  lang: string;
  /** Language code for hreflang links. */
  hreflang: string;
  /** Locale for Open Graph. */
  ogLocale: string;
  meta: { title: string; description: string; ogAlt: string };
  skip: string;
  nav: {
    label: string;
    why: string;
    contract: string;
    how: string;
    features: string;
    apps: string;
    install: string;
    status: string;
    blog: string;
  };
  ui: {
    github: string;
    pypi: string;
    x: string;
    copy: string;
    copied: string;
    replay: string;
    themeToDark: string;
    themeToLight: string;
    langSwitchLabel: string;
    langSwitchText: string;
    home: string;
    newTab: string;
  };
  hero: {
    badge: string;
    badgeNote: string;
    titleBefore: string;
    titleEm: string;
    titleAfter: string;
    lead: string;
    ctaPrimary: string;
    ctaSecondary: string;
    installLabel: string;
    installCommand: string;
    note: string;
  };
  terminal: {
    label: string;
    title: string;
    tag: string;
    prompt: string;
    tagFree: string;
    tagAsked: string;
    say1: string;
    say2: string;
    caption: string;
  };
  principles: {
    eyebrow: string;
    title: string;
    lead: string;
    cards: Record<PrincipleId, Item>;
  };
  contract: {
    eyebrow: string;
    title: string;
    lead: string;
    listTitle: string;
    notes: Record<EventId, string>;
    rulesTitle: string;
    rules: Record<RuleId, Item>;
  };
  architecture: {
    eyebrow: string;
    title: string;
    lead: string;
    layers: Record<LayerId, Item>;
    linkAcp: string;
    linkModels: string;
    extensionsList: string[];
    licenseNote: string;
  };
  features: {
    eyebrow: string;
    title: string;
    lead: string;
    items: Record<FeatureId, Item>;
  };
  apps: {
    eyebrow: string;
    title: string;
    lead: string;
    desktop: {
      name: string;
      badge: string;
      body: string;
      features: string[];
      downloadsTitle: string;
      platforms: Record<DesktopPlatformId, string>;
      download: string;
      notes: string[];
      source: string;
    };
    mobile: {
      name: string;
      badge: string;
      body: string;
      points: string[];
      note: string;
      roadmap: string;
    };
  };
  install: {
    eyebrow: string;
    title: string;
    lead: string;
    tabListLabel: string;
    tabs: Record<TabId, TabText>;
  };
  status: {
    eyebrow: string;
    title: string;
    lead: string;
    columns: { component: string; level: string; role: string; source: string };
    levels: Record<Level, string>;
    where: Record<WhereId, string>;
    descriptions: Record<PackageId, string>;
    next: string;
  };
  evidence: {
    eyebrow: string;
    title: string;
    lead: string;
    tableTitle: string;
    columns: { program: string; passed: string; cost: string };
    tableNote: string[];
    readTitle: string;
    points: string[];
    ctaPost: string;
    ctaReport: string;
  };
  open: {
    eyebrow: string;
    title: string;
    body: string;
    unofficial: string;
    ctaStar: string;
    ctaIssue: string;
    ctaChangelog: string;
  };
  footer: {
    tagline: string;
    groups: { project: string; docs: string; more: string };
    links: Record<FooterLinkId, string>;
    legal: string;
    built: string;
  };
  blog: {
    metaTitle: string;
    metaDescription: string;
    eyebrow: string;
    title: string;
    lead: string;
    rss: string;
    rssTitle: string;
    filterLabel: string;
    filterAll: string;
    filterEn: string;
    filterZh: string;
    langBadgeEn: string;
    langBadgeZh: string;
    draftBadge: string;
    emptyAll: string;
    emptyFiltered: string;
    countAnnouncement: string;
    readMinutes: string;
    updatedLabel: string;
    readOtherLang: string;
    backToBlog: string;
    breadcrumbLabel: string;
    breadcrumbHome: string;
    breadcrumbBlog: string;
    prevPost: string;
    nextPost: string;
    postNavLabel: string;
  };
  notFound: { title: string; body: string; back: string };
}
