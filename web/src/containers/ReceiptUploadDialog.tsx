import { useEffect, useEffectEvent } from 'react';
import { cn } from 'cn';
import { countBy, sortBy } from 'lodash';
import { Check, LoaderCircle, SkipForward, X } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import FormDialogContent from '../components/FormDialogContent';
import { kindOf } from '../components/TransactionKind';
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
import type { Transaction } from '../types/api';
import type { ReceiptUpload } from '../types/store';
import useQueryParam from '../useQueryParam';

type Outcome = 'pending' | 'booked' | 'skipped' | 'failed';

const OUTCOMES: Record<Outcome, { icon: LucideIcon; className: string }> = {
  pending: { icon: LoaderCircle, className: 'text-muted-foreground' },
  booked: { icon: Check, className: 'bg-gain/10 text-gain' },
  skipped: { icon: SkipForward, className: 'bg-muted text-muted-foreground' },
  failed: { icon: X, className: 'bg-destructive/10 text-destructive' },
};

const outcomeOf = (upload: ReceiptUpload): Outcome => {
  if (upload.status !== 'done') return upload.status;
  return upload.result.transactions.length > 0 ? 'booked' : 'skipped';
};

const OutcomeIcon = ({
  outcome,
  small = false,
}: {
  outcome: Outcome;
  small?: boolean;
}) => {
  const { icon: Icon, className } = OUTCOMES[outcome];
  return (
    <span
      className={cn(
        'flex shrink-0 items-center justify-center rounded-full',
        small ? 'size-5' : 'size-8',
        className
      )}
    >
      <Icon
        aria-hidden
        className={cn(
          small ? 'size-3' : 'size-4',
          outcome === 'pending' && 'animate-spin'
        )}
      />
    </span>
  );
};

const UploadSummary = ({ uploads }: { uploads: ReceiptUpload[] }) => {
  const { t } = useTranslation();

  const counts = countBy(uploads, outcomeOf);
  const total = uploads.length;
  const pending = counts.pending ?? 0;
  const isUploading = pending > 0;

  return (
    // The key gives the final outcome an element of its own: screen readers
    // announce an alert when it appears, not when a status turns into one.
    <div
      key={isUploading ? 'progress' : 'outcome'}
      role={isUploading ? 'status' : 'alert'}
      className="grid gap-2"
    >
      <p>
        {isUploading
          ? t('receipts.progress', { settled: total - pending, total })
          : t('receipts.finished', { count: total })}
      </p>
      <ul className="flex flex-wrap gap-x-4 gap-y-2">
        {(['booked', 'skipped', 'failed'] as const)
          .filter(outcome => outcome in counts)
          .map(outcome => (
            <li key={outcome} className="flex items-center gap-1.5">
              <OutcomeIcon outcome={outcome} small />
              <span className="font-medium">
                {counts[outcome]} {t(`receipts.outcomes.${outcome}`)}
              </span>
            </li>
          ))}
      </ul>
    </div>
  );
};

const BookedTransaction = ({ transaction }: { transaction: Transaction }) => {
  const { t } = useTranslation();
  const stocks = useAppSelector(state => state.stocks);

  const { isin, date, units, amount, fees } = transaction;
  const { label, icon: Icon, className } = kindOf(transaction);
  const stock = findStock(stocks, isin);

  return (
    <div className="flex gap-2">
      <Icon aria-hidden className={cn('mt-0.5 size-4 shrink-0', className)} />
      <div className="min-w-0 flex-1">
        <p className="wrap-anywhere">
          {label} {stock ? abbreviateTitle(stock.title, true) : isin}
        </p>
        <p className="text-xs text-muted-foreground">
          {formatDate(date)}
          {units !== 0 &&
            `, ${t('receipts.units', { units: formatUnits(Math.abs(units), { maxDigits: 3 }) })}`}
        </p>
      </div>
      {/* a fee booked on its own has no amount besides it */}
      <span className="shrink-0 font-medium tabular-nums">
        {formatCurrency((amount === 0 ? fees : amount) / 100)}
      </span>
    </div>
  );
};

const UploadDetails = ({ upload }: { upload: ReceiptUpload }) => {
  const { t } = useTranslation();

  if (upload.status === 'pending') return null;
  if (upload.status === 'failed') {
    return (
      <p className="wrap-anywhere text-destructive">
        {/* Parser errors start with the file name, for API clients that send
            several files at once. */}
        {upload.error.message?.replace(`${upload.name}: `, '')}
      </p>
    );
  }

  const { transactions, duplicates } = upload.result;
  return (
    <>
      {transactions.map(transaction => (
        <BookedTransaction key={transaction.id} transaction={transaction} />
      ))}
      {duplicates.length > 0 && (
        <p className="text-muted-foreground">
          {t('receipts.duplicates', { count: duplicates.length })}
        </p>
      )}
      {transactions.length === 0 && duplicates.length === 0 && (
        <p className="text-muted-foreground">{t('receipts.nothingToBook')}</p>
      )}
    </>
  );
};

const UploadItem = ({ upload }: { upload: ReceiptUpload }) => {
  const { t } = useTranslation();
  const outcome = outcomeOf(upload);

  return (
    <li className="flex gap-3 py-3 last:pb-0">
      <span title={t(`receipts.outcomes.${outcome}`)}>
        <OutcomeIcon outcome={outcome} />
        <span className="sr-only">{t(`receipts.outcomes.${outcome}`)}</span>
      </span>
      <div className="grid min-w-0 flex-1 content-center gap-1">
        {/* A failed file has to be found again, so its name is shown in full.
            Banks put underscores instead of spaces into their file names. */}
        <p
          title={upload.name}
          className={cn(
            'font-medium',
            outcome === 'failed' ? 'wrap-anywhere' : 'truncate'
          )}
        >
          {upload.name}
        </p>
        <UploadDetails upload={upload} />
      </div>
    </li>
  );
};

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
      <FormDialogContent className="md:max-w-xl">
        <div className="flex min-w-0 flex-1 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t('receipts.title')}</DialogTitle>
          </DialogHeader>
          <UploadSummary uploads={uploads} />
          <ul className="divide-y border-t md:max-h-[50vh] md:overflow-y-auto">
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
