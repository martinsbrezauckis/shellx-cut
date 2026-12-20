import type { ManualFeatureContent } from './content'

/** The article's readable content, without search results or other pages. */
export function manualArticleText(article: ManualFeatureContent, unavailable?: string): string {
  return [
    article.title,
    article.where,
    '',
    article.description,
    '',
    `Requirement: ${article.requirement}`,
    `Debug/API: ${article.api}`,
    ...(unavailable ? ['', unavailable] : []),
  ].join('\n')
}
