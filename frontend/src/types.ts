export interface User {
  id: number;
  email: string;
  name: string;
  avatar: string;
  role: string;
  sso_provider: string;
  created_at: string;
}

export interface PublicSsoProvider {
  slug: string;
  name: string;
  provider_type: string;
  is_primary: boolean;
  configured: boolean;
}

export interface BootstrapData {
  app: string;
  public_base_url: string;
  oussamma_base_url: string;
  allow_dev_sandbox: boolean;
  design: { theme: string; custom_accent: string };
  sso_providers: PublicSsoProvider[];
  ai_enabled: boolean;
  ai_provider: string;
  ai_model: string;
  ecosystem_connected: boolean;
  ecosystem_source: string;
}

export interface Account {
  id: number;
  user_id: number;
  name: string;
  bank: string;
  account_type: string;
  currency: string;
  initial_balance: number;
  current_balance: number;
  overdraft_limit: number;
  created_at: string;
}

export interface Transaction {
  id: number;
  user_id: number;
  account_id: number;
  account_name: string;
  tx_date: string;
  label: string;
  merchant: string;
  category: string;
  tx_type: 'expense' | 'income' | 'transfer';
  amount: number;
  is_recurring: boolean;
  notes: string;
  created_at: string;
}

export interface BudgetCategory {
  id: number;
  user_id: number;
  category: string;
  monthly_limit: number;
  spent: number;
}

export interface SummaryData {
  month: string;
  income_total: number;
  expense_total: number;
  transfer_total: number;
  recurring_total?: number;
  net_cashflow: number;
  coach_tips?: string[];
  by_category: { category: string; amount: number }[];
  by_day: { date: string; amount: number }[];
  budgets: BudgetCategory[];
}

export interface AiInsightReport {
  id: number;
  month: string;
  score: number;
  summary: string;
  report_json: {
    score?: number;
    summary?: string;
    strengths?: string[];
    alerts?: string[];
    recommendations?: string[];
    savings_potential_eur?: number;
    used_ai?: boolean;
    ai_provider?: string;
    raw?: string;
  };
  created_at: string;
}

export interface AgentAction {
  action: string;
  summary: string;
  ok: boolean;
}

export interface AgentAlert {
  level: 'danger' | 'warning' | 'info';
  title: string;
  detail: string;
}

export interface ChatMessage {
  id: number;
  role: 'user' | 'assistant';
  content: string;
  actions?: AgentAction[];
  created_at: string;
}
