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

interface Props {
  open: boolean;
  onClose: () => void;
}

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
      <Alert>
        <LoaderCircle className="animate-spin" />
        <AlertTitle>{t('receipts.uploading')}</AlertTitle>
        <AlertDescription>
          {t('receipts.progress', { settled, total: uploads.length })}
        </AlertDescription>
      </Alert>
    );
  }

  return (
    <Alert variant={failed > 0 ? 'destructive' : 'default'}>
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

const ReceiptUploadDialog = ({ open, onClose }: Props) => {
  const { t } = useTranslation();
  const uploads = useAppSelector(state => state.receipts.uploads);

  return (
    <Dialog
      open={open && uploads.length > 0}
      onOpenChange={isOpen => !isOpen && onClose()}
    >
      <FormDialogContent>
        <div className="flex min-w-0 flex-1 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t('receipts.title')}</DialogTitle>
          </DialogHeader>
          <UploadSummary uploads={uploads} />
          <ul className="grid gap-3 text-sm md:max-h-[50vh] md:overflow-y-auto">
            {uploads.map(upload => (
              <UploadItem key={upload.id} upload={upload} />
            ))}
          </ul>
          <DialogFooter className="mt-auto">
            <Button type="button" onClick={onClose}>
              {t('common.close')}
            </Button>
          </DialogFooter>
        </div>
      </FormDialogContent>
    </Dialog>
  );
};

export default ReceiptUploadDialog;
