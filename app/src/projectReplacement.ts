export async function guardProjectReplacement(
  readStatus: () => Promise<{ dirty: boolean; revision: string }>,
  confirm: () => Promise<boolean>,
): Promise<string | null> {
  const status = await readStatus().catch(() => null);
  if (status?.dirty !== false && !(await confirm())) return null;
  if (!status?.revision) throw new Error('Không xác minh được trạng thái project. Hãy thử lại.');
  return status.revision;
}
