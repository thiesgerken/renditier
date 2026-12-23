import { act } from 'react';

import { uploadReceipts } from '../slices/receipts';
import { createAppStore } from '../store';
import { render } from '../testing';
import ReceiptUploadDialog from './ReceiptUploadDialog';

const booked = {
  id: 1,
  accountId: 7,
  isin: 'IE00BK5BQT80',
  date: '2026-03-01T10:30:15Z',
  units: 2,
  amount: -15000,
  fees: -100,
  comments: '',
  onvistaExchangeId: null,
  exchange: 'Xetra',
  receiptNumber: 42,
};

describe('the receipt upload', () => {
  let cleanup: () => void;
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it('books the files around a bad one and shows what became of each', async () => {
    const fetch = vi
      .fn()
      .mockResolvedValueOnce(
        Response.json({ transactions: [booked], duplicates: [] })
      )
      .mockResolvedValueOnce(
        Response.json(
          { error: 'bad.pdf: unknown receipt type' },
          { status: 400 }
        )
      )
      .mockResolvedValueOnce(
        Response.json({ transactions: [], duplicates: [booked] })
      );
    vi.stubGlobal('fetch', fetch);
    const store = createAppStore();
    cleanup = await render(
      <ReceiptUploadDialog open onClose={() => undefined} />,
      store
    );

    await act(() =>
      store.dispatch(
        uploadReceipts(
          ['good.pdf', 'bad.pdf', 'again.pdf'].map(n => new File(['x'], n))
        )
      )
    );

    expect(fetch).toHaveBeenCalledTimes(3);
    expect(document.querySelector('[role=alert]')?.textContent).toBe(
      'Eine Datei ist fehlgeschlagen' +
        'Es wurde eine Transaktion hinzugefügt. ' +
        'Eine war bereits gebucht und wurde übersprungen.'
    );
    const [good, bad, again] = [...document.querySelectorAll('li')].map(
      li => li.textContent
    );
    expect(good).toContain('IE00BK5BQT80');
    expect(bad).toBe('bad.pdfunknown receipt type');
    expect(again).toContain('Eine war bereits gebucht');
  });
});
