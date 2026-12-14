"use client";

import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiGet, apiPost, apiPostFormData, apiDelete, apiPut } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import type { Contact, ContactBook, ContactInput, CsvMapping, CsvMappingNeeded, ImportResult } from "@/types/contact";

/** Reload the lists after a write; a refused write (an address book's
 * server said no, or the contact changed there) shown, and the lists
 * reloaded too, since the server's copy may have been fetched. */
function useContactWrite() {
  const queryClient = useQueryClient();
  return {
    onError: (err: unknown) => toast.error(errorMessage(err)),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["contacts"] });
      queryClient.invalidateQueries({ queryKey: ["contacts-all-for-autocomplete"] });
      queryClient.invalidateQueries({ queryKey: ["calendar-caldav"] });
    },
  };
}

export function useCreateContact() {
  const write = useContactWrite();
  return useMutation({
    mutationFn: (body: ContactInput & { is_favorite?: boolean }) => apiPost<Contact>("/contacts", body as Record<string, unknown>),
    ...write,
  });
}

export function useUpdateContact() {
  const write = useContactWrite();
  return useMutation({
    mutationFn: (body: ContactInput & { id: string; is_favorite?: boolean; source?: string }) =>
      apiPost<Contact>("/contacts", body as Record<string, unknown>),
    ...write,
  });
}

/** The star only: nothing else of the contact is sent (an older copy here
 * must not write its fields back to the address book). */
export function useSetFavorite() {
  const write = useContactWrite();
  return useMutation({
    mutationFn: ({ id, is_favorite }: { id: string; is_favorite: boolean }) =>
      apiPut<Contact>(`/contacts/${encodeURIComponent(id)}/favorite`, { is_favorite }),
    ...write,
  });
}

export function useDeleteContact() {
  const write = useContactWrite();
  return useMutation({
    mutationFn: (id: string) => apiDelete(`/contacts/${id}`),
    ...write,
  });
}

/** Address books of calendar & contacts accounts with Contacts on (`can_write`: new contacts can go there). */
export function useContactBooks(enabled = true) {
  return useQuery({
    queryKey: ["contact-books"],
    queryFn: async () => (await apiGet<{ books: ContactBook[] }>("/contacts/books")).books,
    enabled,
    staleTime: 60 * 1000,
  });
}

/** Import a .vcf or .csv file. A CSV file of a layout Rave does not know
 * answers with its columns and first rows instead (nothing imported); it is
 * sent again with the `mapping` the user chose. */
export function useImportContacts() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ file, mapping }: { file: File; mapping?: CsvMapping }) => {
      const formData = new FormData();
      formData.append("file", file);
      if (mapping) formData.append("mapping", JSON.stringify(mapping));
      return apiPostFormData<ImportResult | CsvMappingNeeded>("/contacts/import", formData);
    },
    onSuccess: (r) => {
      if ("needs_mapping" in r) return;
      queryClient.invalidateQueries({ queryKey: ["contacts"] });
      queryClient.invalidateQueries({ queryKey: ["contacts-all-for-autocomplete"] });
      // Labels and categories may have made groups and put contacts in them.
      queryClient.invalidateQueries({ queryKey: ["contact-groups"] });
      queryClient.invalidateQueries({ queryKey: ["contact-group-members"] });
      queryClient.invalidateQueries({ queryKey: ["contact-groups-for"] });
    },
  });
}

export function useAutocomplete(query: string) {
  return useQuery({
    queryKey: ["contacts-autocomplete", query],
    queryFn: async () => {
      const res = await apiGet<{ suggestions: { email: string; name: string }[] }>(
        `/contacts/autocomplete?q=${encodeURIComponent(query)}&limit=10`,
      );
      return res.suggestions;
    },
    enabled: query.length >= 2,
  });
}

/** Whether this address is in the address book (from the autocomplete list, fetched once). */
export function useIsContact(email: string): boolean {
  const { data } = useQuery({
    queryKey: ["contacts-all-for-autocomplete"],
    queryFn: () =>
      apiGet<{ suggestions: { email: string; source?: string }[] }>("/contacts/autocomplete/all"),
    staleTime: 5 * 60 * 1000,
  });
  const lower = email.toLowerCase();
  return !!data?.suggestions.some((s) => s.source === "contact" && s.email.toLowerCase() === lower);
}
