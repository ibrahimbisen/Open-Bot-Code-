import type { ClientAgentModelOption, HostAnalytics } from "@codebot/contracts/ipc";

export function withModelNames(report: HostAnalytics, models: readonly ClientAgentModelOption[]): HostAnalytics {
  if (models.length === 0 || report.models.length === 0) return report;
  const names = new Map(models.map((model) => [`${model.provider}\u0000${model.id}`, model.name]));
  return {
    ...report,
    models: report.models.map((row) => {
      const name = names.get(`${row.provider}\u0000${row.model}`);
      return name ? { ...row, model: name } : row;
    }),
  };
}
