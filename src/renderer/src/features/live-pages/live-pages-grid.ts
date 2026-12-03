export const CARD_GAP = 16;
const CARD_MIN_WIDTH = 280;
const CARD_MAX_WIDTH = 480;
const CARD_FOOT_HEIGHT = 86;
const THUMB_RATIO = 10 / 16;

export interface LivePagesGrid {
  columns: number;
  cardWidth: number;
  cardHeight: number;
  rowHeight: number;
}

export function livePagesGrid(width: number, pages: number): LivePagesGrid {
  const fitting = Math.max(1, Math.floor((width + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)));
  const columns = Math.max(1, Math.min(fitting, pages));
  const cardWidth = Math.min(CARD_MAX_WIDTH, Math.floor((width - CARD_GAP * (columns - 1)) / columns));
  const cardHeight = Math.round(cardWidth * THUMB_RATIO) + CARD_FOOT_HEIGHT;
  return { columns, cardWidth, cardHeight, rowHeight: cardHeight + CARD_GAP };
}
