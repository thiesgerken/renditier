import { useEffect, useEffectEvent } from 'react';
import { sortBy } from 'lodash';
import { CircleAlert, CircleCheck, LoaderCircle } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import FormDialogContent from '../components/FormDialogContent';
import { Alert, AlertDescription, AlertTitle } from '../components/ui/alert';
import { Button } from '../components/ui/button';
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../components/ui/dialog';
import { formatCurrency, formatDate, formatUnits } from '../format';
import { abbreviateTitle, findStock } from '../selectors/stocks';
import { useAppSelector } from '../store';
import type { ReceiptImport } from '../types/api';
import type { ReceiptUpload } from '../types/store';
import useQueryParam from '../useQueryParam';

const useImportSummary = () => {
  const { t } = useTranslation();

  return (added: number, skipped: number) =>
    [
      t('receipts.added', { count: added }),
      skipped > 0 && t('receipts.skipped', { count: skipped }),
    ]
      .filter(Boolean)
      .join(' ');
};

const UploadSummary = ({ uploads }: { uploads: ReceiptUpload[] }) => {
  const { t } = useTranslation();
  const importSummary = useImportSummary();

  const results = uploads.flatMap(u => (u.status === 'done' ? [u.result] : []));
  const failed = uploads.filter(u => u.status === 'failed').length;
  const settled = results.length + failed;

  if (settled < uploads.length) {
    return (
      <Alert key="progress" role="status">
        <LoaderCircle className="animate-spin" />
        <AlertTitle>{t('receipts.uploading')}</AlertTitle>
        <AlertDescription>
          {t('receipts.progress', { settled, total: uploads.length })}
        </AlertDescription>
      </Alert>
    );
  }

  // The keys give the outcome an element of its own: screen readers announce an
  // alert when it appears, not when a status turns into one.
  return (
    <Alert key="outcome" variant={failed > 0 ? 'destructive' : 'default'}>
      {failed > 0 ? <CircleAlert /> : <CircleCheck />}
      <AlertTitle>
        {failed > 0
          ? t('receipts.failed', { count: failed })
          : t('receipts.succeeded')}
      </AlertTitle>
      <AlertDescription>
        {importSummary(
          results.flatMap(r => r.transactions).length,
          results.flatMap(r => r.duplicates).length
        )}
      </AlertDescription>
    </Alert>
  );
};

const ImportResult = ({ result }: { result: ReceiptImport }) => {
  const { t } = useTranslation();
  const importSummary = useImportSummary();
  const stocks = useAppSelector(state => state.stocks);

  return (
    <div className="text-muted-foreground">
      {result.transactions.map(x => {
        const found = findStock(stocks, x.isin);

        return (
          <p key={x.id}>
            {t('receipts.transaction', {
              date: formatDate(x.date),
              units: formatUnits(x.units, { maxDigits: 2 }),
              stock: found ? abbreviateTitle(found.title, true) : x.isin,
              amount: formatCurrency(x.amount / 100),
            })}
          </p>
        );
      })}
      {(result.transactions.length === 0 || result.duplicates.length > 0) && (
        <p>
          {importSummary(result.transactions.length, result.duplicates.length)}
        </p>
      )}
    </div>
  );
};

const UploadItem = ({ upload }: { upload: ReceiptUpload }) => (
  <li className="flex gap-2">
    {upload.status === 'pending' && (
      <LoaderCircle className="mt-0.5 size-4 shrink-0 animate-spin text-muted-foreground" />
    )}
    {upload.status === 'done' && (
      <CircleCheck className="mt-0.5 size-4 shrink-0" />
    )}
    {upload.status === 'failed' && (
      <CircleAlert className="mt-0.5 size-4 shrink-0 text-destructive" />
    )}
    {/* Banks put underscores instead of spaces into their file names. */}
    <div className="min-w-0 wrap-anywhere">
      <p className="font-medium">{upload.name}</p>
      {upload.status === 'done' && <ImportResult result={upload.result} />}
      {upload.status === 'failed' && (
        <p className="text-destructive">
          {/* Parser errors start with the file name, for API clients that send
              several files at once. */}
          {upload.error.message?.replace(`${upload.name}: `, '')}
        </p>
      )}
    </div>
  </li>
);

const ReceiptUploadDialog = () => {
  const { t } = useTranslation();
  const uploads = useAppSelector(state => state.receipts.uploads);
  const [openParam, setOpenParam] = useQueryParam('upload');
  const isOpen = openParam !== null;
  const isUploading = uploads.some(u => u.status === 'pending');

  // The back button removes the parameter. While files are pending it has to
  // come back, or the dialog would vanish with the last file and its outcome.
  // Only when it is missing, not on every render: the router commits the new
  // location late, and files settling meanwhile would each add a history entry.
  const isParamMissing = isUploading && !isOpen;
  const restoreParam = useEffectEvent(() => setOpenParam(true));
  useEffect(() => {
    if (isParamMissing) restoreParam();
  }, [isParamMissing]);

  const close = () => setOpenParam(null);

  return (
    <Dialog
      // A second selection next to a running one could book a receipt twice, so
      // nothing closes the dialog before every file is settled.
      open={isUploading || (isOpen && uploads.length > 0)}
      onOpenChange={() => !isUploading && close()}
    >
      <FormDialogContent>
        <div className="flex min-w-0 flex-1 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t('receipts.title')}</DialogTitle>
          </DialogHeader>
          <UploadSummary uploads={uploads} />
          <ul className="grid gap-3 text-sm md:max-h-[50vh] md:overflow-y-auto">
            {sortBy(uploads, u => u.status !== 'failed').map(upload => (
              <UploadItem key={upload.id} upload={upload} />
            ))}
          </ul>
          <DialogFooter className="mt-auto">
            <Button type="button" disabled={isUploading} onClick={close}>
              {t('common.close')}
            </Button>
          </DialogFooter>
        </div>
      </FormDialogContent>
    </Dialog>
  );
};

export default ReceiptUploadDialog;
