import { act } from 'react';
import { MemoryRouter, useNavigate } from 'react-router-dom';
import type { NavigateFunction } from 'react-router-dom';

import { uploadReceipts } from '../slices/receipts';
import { createAppStore } from '../store';
import { clickButton, render } from '../testing';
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

const pdfs = (...names: string[]) => names.map(n => new File(['x'], n));

const listed = () =>
  [...document.querySelectorAll('li:has([title])')].map(li => li.textContent);

describe('the receipt upload', () => {
  let navigate: NavigateFunction;
  const Navigator = () => {
    navigate = useNavigate();
    return null;
  };

  let cleanup: () => void;
  const renderDialog = async () => {
    const store = createAppStore();
    cleanup = await render(
      <MemoryRouter initialEntries={['/', '/transactions']}>
        <Navigator />
        <ReceiptUploadDialog />
      </MemoryRouter>,
      store
    );
    return store;
  };

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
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
    const store = await renderDialog();

    await act(() =>
      store.dispatch(uploadReceipts(pdfs('good.pdf', 'bad.pdf', 'again.pdf')))
    );

    expect(fetch).toHaveBeenCalledTimes(3);
    expect(document.querySelector('[role=alert]')?.textContent).toBe(
      '3 Dateien verarbeitet1 gebucht1 übersprungen1 fehlgeschlagen'
    );
    const [bad, good, again] = listed();
    expect(good).toContain('IE00BK5BQT80');
    expect(bad).toBe('fehlgeschlagenbad.pdfunknown receipt type');
    expect(again).toBe('übersprungenagain.pdfBereits gebucht');
  });

  it('shows a dividend by its amount and a separate fee by the fee', async () => {
    const payout = { ...booked, units: 0, amount: 1300, fees: 0 };
    const custodyFee = { ...booked, id: 2, units: 0, amount: 0, fees: -66 };
    vi.stubGlobal(
      'fetch',
      vi.fn(() =>
        Promise.resolve(
          Response.json({ transactions: [payout, custodyFee], duplicates: [] })
        )
      )
    );
    const store = await renderDialog();

    await act(() => store.dispatch(uploadReceipts(pdfs('both.pdf'))));

    const [both] = listed();
    expect(both).toMatch(/Dividende IE00BK5BQT80.*13,00\s€/);
    expect(both).toMatch(/Gebühr IE00BK5BQT80.*-0,66\s€/);
    expect(both).not.toContain('Stück');
  });

  it('stays open until every file is settled', async () => {
    let respond: (response: Response) => void = () => undefined;
    const response = new Promise<Response>(resolve => {
      respond = resolve;
    });
    vi.stubGlobal(
      'fetch',
      vi.fn(() => response)
    );
    const store = await renderDialog();
    const dialog = () => document.querySelector('[role=dialog]');

    let upload: Promise<void> | undefined;
    await act(async () => {
      upload = store.dispatch(uploadReceipts(pdfs('slow.pdf')));
      await Promise.resolve();
    });
    const opened = dialog();
    expect(opened).not.toBeNull();

    await act(async () => navigate(-1));
    act(() => {
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    });
    await clickButton('Schließen');
    // The same element, so it did not close and reopen in between.
    expect(dialog()).toBe(opened);

    await act(async () => {
      respond(Response.json({ transactions: [booked], duplicates: [] }));
      await upload;
    });
    expect(dialog()).toBe(opened);

    await act(async () => navigate(-1));
    expect(dialog()).toBeNull();
  });

  it('says why the browser could not read a file', async () => {
    vi.spyOn(FileReader.prototype, 'readAsDataURL').mockImplementation(
      function (this: FileReader) {
        vi.spyOn(this, 'error', 'get').mockReturnValue(
          new DOMException('The file could not be read', 'NotReadableError')
        );
        this.dispatchEvent(new ProgressEvent('error'));
      }
    );
    const store = await renderDialog();

    await act(() => store.dispatch(uploadReceipts(pdfs('moved.pdf'))));

    expect(listed()).toEqual([
      'fehlgeschlagenmoved.pdfThe file could not be read',
    ]);
  });
});
