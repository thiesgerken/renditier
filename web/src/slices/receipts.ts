import { createSlice, miniSerializeError, nanoid } from '@reduxjs/toolkit';
import type { PayloadAction } from '@reduxjs/toolkit';

import { fetchJson } from '../api';
import type { FileContents, ReceiptImport } from '../types/api';
import type { AppThunk } from '../store';
import type { ReceiptsState, ReceiptUpload } from '../types/store';
import { invalidateTransactions } from './transactions';

const initialState: ReceiptsState = { uploads: [] };

const readFile = (file: File) =>
  new Promise<FileContents>((resolve, reject) => {
    const fr = new FileReader();
    fr.onerror = reject;
    fr.onload = () => {
      // readAsDataURL always resolves to a string; the check is only what
      // narrows `string | ArrayBuffer | null`.
      if (typeof fr.result !== 'string') {
        reject(Error('FileReader did not produce a string'));
        return;
      }
      // "data:application/pdf;base64,<bytes>"
      const bytes = fr.result.slice(fr.result.indexOf(',') + 1);
      resolve({ name: file.name, bytes });
    };
    fr.readAsDataURL(file);
  });

const receipts = createSlice({
  name: 'receipts',
  initialState,
  reducers: {
    // Files picked while an earlier selection is still uploading join its list.
    uploadsQueued: (state, action: PayloadAction<ReceiptUpload[]>) => {
      const isUploading = state.uploads.some(u => u.status === 'pending');
      state.uploads = isUploading
        ? [...state.uploads, ...action.payload]
        : action.payload;
    },
    uploadSettled: (state, action: PayloadAction<ReceiptUpload>) => {
      state.uploads = state.uploads.map(u =>
        u.id === action.payload.id ? action.payload : u
      );
    },
  },
});

const { uploadsQueued, uploadSettled } = receipts.actions;

const uploadReceipt = async (
  id: string,
  file: File
): Promise<ReceiptUpload> => {
  const { name } = file;
  try {
    const result = await fetchJson<ReceiptImport>('/api/receipts', {
      method: 'POST',
      body: JSON.stringify([await readFile(file)]),
    });
    return { id, name, status: 'done', result };
  } catch (error) {
    return { id, name, status: 'failed', error: miniSerializeError(error) };
  }
};

// The API books all files of a request or none, so every file gets its own
// request. One after the other, because the server only recognizes a receipt
// that was picked twice once the first copy is booked.
export const uploadReceipts =
  (files: File[]): AppThunk<Promise<void>> =>
  async dispatch => {
    const queue = files.map(file => ({ id: nanoid(), file }));
    dispatch(
      uploadsQueued(
        queue.map(({ id, file }) => ({
          id,
          name: file.name,
          status: 'pending',
        }))
      )
    );

    for (const { id, file } of queue) {
      dispatch(uploadSettled(await uploadReceipt(id, file)));
    }
    dispatch(invalidateTransactions());
  };

export default receipts.reducer;
