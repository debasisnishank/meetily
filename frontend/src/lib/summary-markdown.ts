import { RefObject } from 'react';
import { Summary } from '@/types';
import { BlockNoteSummaryViewRef } from '@/components/AISummary/BlockNoteSummaryView';

/**
 * Resolves the current summary to a plain markdown string, trying the live BlockNote editor
 * first (most up to date, including unsaved edits), then the summary's own `markdown` field,
 * then converting the legacy `{title, blocks}` section format as a last resort.
 */
export async function getSummaryMarkdown(
  aiSummary: Summary | null,
  blockNoteSummaryRef: RefObject<BlockNoteSummaryViewRef>
): Promise<string> {
  if (blockNoteSummaryRef.current?.getMarkdown) {
    const fromRef = await blockNoteSummaryRef.current.getMarkdown();
    if (fromRef) return fromRef;
  }

  if (aiSummary && 'markdown' in aiSummary) {
    const fromField = (aiSummary as any).markdown;
    if (fromField) return fromField;
  }

  if (aiSummary) {
    const sections = Object.entries(aiSummary)
      .filter(([key]) => key !== 'markdown' && key !== 'summary_json' && key !== '_section_order' && key !== 'MeetingName')
      .map(([, section]) => {
        if (section && typeof section === 'object' && 'title' in section && 'blocks' in section) {
          const sectionTitle = `## ${section.title}\n\n`;
          const sectionContent = section.blocks
            .map((block: any) => `- ${block.content}`)
            .join('\n');
          return sectionTitle + sectionContent;
        }
        return '';
      })
      .filter(s => s.trim())
      .join('\n\n');
    if (sections.trim()) return sections;
  }

  return '';
}
