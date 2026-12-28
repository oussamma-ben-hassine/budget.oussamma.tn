import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Wallet,
  TrendingUp,
  TrendingDown,
  Sparkles,
  Plus,
  Upload,
  Settings,
  LogOut,
  Trash2,
  Send,
  RefreshCw,
  ShieldCheck,
  AlertTriangle,
  PieChart,
  List,
  FileText,
  CreditCard,
  Bot,
  Camera,
  CheckCircle2,
  Home,
  Zap,
  Shield,
  Smartphone,
  ShoppingBag,
  Utensils,
  Car,
  Banknote,
  Landmark,
  Dumbbell,
  Repeat,
  AlertCircle,
  ArrowLeftRight,
  Package,
} from 'lucide-react';
import { apiFetch, apiUploadFile, getToken, setToken, startSsoLogin } from './api';
import type {
  Account,
  AgentAlert,
  AiInsightReport,
  BootstrapData,
  ChatMessage,
  SummaryData,
  Transaction,
  User,
} from './types';

const CATEGORIES = [
  'Logement',
  'Énergie',
  'Assurances',
  'Télécom',
  'Courses',
  'Restauration',
  'Transport',
  'Retraits Tunisie',
  'Retraits DAB',
  'Sport & Loisirs',
  'Abonnements',
  'Paiement 4X',
  'Frais bancaires',
  'Salaire',
  'Remboursements & Revenus',
  'Transfert interne',
  'Divers',
] as const;

const CHART_SHADES = [
  'var(--text)',
  'color-mix(in srgb, var(--text) 78%, transparent)',
  'color-mix(in srgb, var(--text) 62%, transparent)',
  'color-mix(in srgb, var(--text) 48%, transparent)',
  'color-mix(in srgb, var(--text) 36%, transparent)',
  'color-mix(in srgb, var(--text) 26%, transparent)',
  'color-mix(in srgb, var(--text) 18%, transparent)',
  'color-mix(in srgb, var(--text) 12%, transparent)',
];

function CategoryIcon({ category, size = 13 }: { category: string; size?: number }) {
  const props = { size, strokeWidth: 1.85, style: { flexShrink: 0, opacity: 0.78 } };
  switch (category) {
    case 'Logement':
      return <Home {...props} />;
    case 'Énergie':
      return <Zap {...props} />;
    case 'Assurances':
      return <Shield {...props} />;
    case 'Télécom':
      return <Smartphone {...props} />;
    case 'Courses':
      return <ShoppingBag {...props} />;
    case 'Restauration':
      return <Utensils {...props} />;
    case 'Transport':
      return <Car {...props} />;
    case 'Retraits Tunisie':
      return <Banknote {...props} />;
    case 'Retraits DAB':
      return <Landmark {...props} />;
    case 'Sport & Loisirs':
      return <Dumbbell {...props} />;
    case 'Abonnements':
      return <Repeat {...props} />;
    case 'Paiement 4X':
      return <CreditCard {...props} />;
    case 'Frais bancaires':
      return <AlertCircle {...props} />;
    case 'Salaire':
    case 'Remboursements & Revenus':
      return <TrendingUp {...props} />;
    case 'Transfert interne':
      return <ArrowLeftRight {...props} />;
    default:
      return <Package {...props} />;
  }
}

function fmtEur(n: number): string {
  return new Intl.NumberFormat('fr-FR', { style: 'currency', currency: 'EUR' }).format(n);
}

function DonutChart({ items, total }: { items: { category: string; amount: number }[]; total: number }) {
  const size = 164;
  const stroke = 20;
  const r = (size - stroke) / 2;
  const circ = 2 * Math.PI * r;
  let offset = 0;

  if (total <= 0 || items.length === 0) {
    return (
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle cx={size / 2} cy={size / 2} r={r} fill="none" stroke="var(--surface-2)" strokeWidth={stroke} />
        <text x="50%" y="50%" textAnchor="middle" dy=".35em" fontSize="13" fill="var(--muted)">0 €</text>
      </svg>
    );
  }

  return (
    <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} style={{ flexShrink: 0 }}>
      {items.slice(0, 8).map((item, idx) => {
        const pct = item.amount / total;
        const dash = pct * circ;
        const currentOffset = offset;
        offset += dash;
        const shade = CHART_SHADES[idx % CHART_SHADES.length];
        return (
          <circle
            key={item.category}
            cx={size / 2}
            cy={size / 2}
            r={r}
            fill="none"
            stroke={shade}
            strokeWidth={stroke}
            strokeDasharray={`${dash} ${circ - dash}`}
            strokeDashoffset={-currentOffset}
            transform={`rotate(-90 ${size / 2} ${size / 2})`}
            style={{ transition: 'stroke-dasharray 0.5s ease' }}
          />
        );
      })}
      <text x="50%" y="45%" textAnchor="middle" fontSize="10" letterSpacing="0.06em" fill="var(--muted)" fontWeight="700">
        DÉPENSES
      </text>
      <text x="50%" y="59%" textAnchor="middle" fontSize="15" fill="var(--text)" fontWeight="800">
        {Math.round(total)} €
      </text>
    </svg>
  );
}

export default function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapData | null>(null);
  const [user, setUser] = useState<User | null>(null);
  const [loading, setLoading] = useState(true);
  const [tab, setTab] = useState<'dashboard' | 'transactions' | 'budgets' | 'ai' | 'admin'>('ai');
  const [month, setMonth] = useState(() => new Date().toISOString().slice(0, 7));

  const [accounts, setAccounts] = useState<Account[]>([]);
  const [transactions, setTransactions] = useState<Transaction[]>([]);
  const [summary, setSummary] = useState<SummaryData | null>(null);
  const [reports, setReports] = useState<AiInsightReport[]>([]);
  const [chatMsgs, setChatMsgs] = useState<ChatMessage[]>([]);
  const [alerts, setAlerts] = useState<AgentAlert[]>([]);
  const [errorMsg, setErrorMsg] = useState('');
  const [importStatus, setImportStatus] = useState('');
  const [receiptStatus, setReceiptStatus] = useState('');
  const receiptInputRef = useRef<HTMLInputElement | null>(null);

  const [txDate, setTxDate] = useState(() => new Date().toISOString().slice(0, 10));
  const [txAccountId, setTxAccountId] = useState<number>(0);
  const [txLabel, setTxLabel] = useState('');
  const [txAmount, setTxAmount] = useState('');
  const [txType, setTxType] = useState<'expense' | 'income' | 'transfer'>('expense');
  const [txCat, setTxCat] = useState('');
  const [importText, setImportText] = useState('');
  const [searchQ, setSearchQ] = useState('');
  const [filterCat, setFilterCat] = useState('');
  const [dragging, setDragging] = useState(false);
  const [uploading, setUploading] = useState(false);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const [newAccName, setNewAccName] = useState('');
  const [newAccBank, setNewAccBank] = useState('');
  const [newAccInit, setNewAccInit] = useState('0');
  const [newAccOverdraft, setNewAccOverdraft] = useState('0');

  const [budgetCat, setBudgetCat] = useState('Courses');
  const [budgetLimit, setBudgetLimit] = useState('250');

  const [chatInput, setChatInput] = useState('');
  const [aiBusy, setAiBusy] = useState(false);

  const [adminSso, setAdminSso] = useState<any>(null);
  const [ssoCid, setSsoCid] = useState('');
  const [ssoCsec, setSsoCsec] = useState('');
  const [syncCid, setSyncCid] = useState('');
  const [syncCsec, setSyncCsec] = useState('');

  useEffect(() => {
    const hash = window.location.hash;
    if (hash.includes('token=')) {
      const m = hash.match(/token=([^&]+)/);
      if (m?.[1]) {
        setToken(decodeURIComponent(m[1]));
        window.history.replaceState(null, '', window.location.pathname);
      }
    }
    init();
  }, []);

  async function init() {
    setLoading(true);
    try {
      const bs = await apiFetch<BootstrapData>('/api/bootstrap');
      setBootstrap(bs);
      if (bs.design?.theme) {
        document.documentElement.setAttribute('data-theme', bs.design.theme);
      }
      if (getToken()) {
        const me = await apiFetch<User>('/api/auth/me');
        setUser(me);
        await refreshData(month);
      }
    } catch {
      setToken('');
      setUser(null);
    } finally {
      setLoading(false);
    }
  }

  async function refreshData(targetMonth: string) {
    const [accs, txs, sum, reps, chats, alertRes] = await Promise.all([
      apiFetch<Account[]>('/api/accounts'),
      apiFetch<Transaction[]>(`/api/transactions?month=${encodeURIComponent(targetMonth)}`),
      apiFetch<SummaryData>(`/api/summary?month=${encodeURIComponent(targetMonth)}`),
      apiFetch<AiInsightReport[]>('/api/ai/reports'),
      apiFetch<ChatMessage[]>('/api/agent/chat'),
      apiFetch<{ alerts: AgentAlert[] }>(`/api/agent/alerts?month=${encodeURIComponent(targetMonth)}`).catch(() => ({ alerts: [] })),
    ]);
    setAccounts(accs);
    if (accs.length > 0 && txAccountId === 0) setTxAccountId(accs[0].id);
    setTransactions(txs);
    setSummary(sum);
    setReports(reps);
    setChatMsgs(chats);
    setAlerts(alertRes.alerts || []);
  }

  useEffect(() => {
    if (user) {
      refreshData(month).catch((e) => setErrorMsg(e.message));
    }
  }, [month]);

  async function handleDevLogin() {
    try {
      const res = await apiFetch<{ token: string; user: User }>('/api/auth/dev-login', {
        method: 'POST',
        body: JSON.stringify({}),
      });
      setToken(res.token);
      setUser(res.user);
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    }
  }

  async function handleAddTx(e: React.FormEvent) {
    e.preventDefault();
    setErrorMsg('');
    try {
      await apiFetch('/api/transactions', {
        method: 'POST',
        body: JSON.stringify({
          account_id: txAccountId || accounts[0]?.id,
          tx_date: txDate,
          label: txLabel,
          amount: parseFloat(txAmount.replace(',', '.')),
          tx_type: txType,
          category: txCat || undefined,
        }),
      });
      setTxLabel('');
      setTxAmount('');
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    }
  }

  async function handleFilesUpload(files: FileList | null) {
    if (!files || files.length === 0) return;
    setUploading(true);
    setErrorMsg('');
    setImportStatus('');
    let totalImported = 0;
    let totalDetected = 0;
    let totalSkipped = 0;
    try {
      for (const file of Array.from(files)) {
        const fd = new FormData();
        fd.append('account_id', String(txAccountId || accounts[0]?.id || 1));
        fd.append('file', file);
        const res = await apiUploadFile<{ detected: number; imported: number; skipped: number; file: string }>(
          '/api/transactions/import-file',
          fd
        );
        totalDetected += res.detected;
        totalImported += res.imported;
        totalSkipped += res.skipped;
      }
      setImportStatus(
        `✅ ${totalImported} opération(s) importée(s) (${totalDetected} détectée(s), ${totalSkipped} doublon(s) ignoré(s)).`
      );
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    } finally {
      setUploading(false);
    }
  }

  async function handleImportText() {
    setErrorMsg('');
    setImportStatus('');
    try {
      const res = await apiFetch<{ imported: number; skipped?: number }>('/api/transactions/import', {
        method: 'POST',
        body: JSON.stringify({
          account_id: txAccountId || accounts[0]?.id,
          raw_text: importText,
          use_ai: true,
        }),
      });
      setImportText('');
      setImportStatus(`✅ ${res.imported} opération(s) importée(s) !`);
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    }
  }

  async function handleDeleteTx(id: number) {
    await apiFetch(`/api/transactions/${id}`, { method: 'DELETE' });
    await refreshData(month);
  }

  async function handleAddAccount(e: React.FormEvent) {
    e.preventDefault();
    await apiFetch('/api/accounts', {
      method: 'POST',
      body: JSON.stringify({
        name: newAccName,
        bank: newAccBank,
        initial_balance: parseFloat(newAccInit) || 0,
        overdraft_limit: parseFloat(newAccOverdraft) || 0,
      }),
    });
    setNewAccName('');
    setNewAccBank('');
    await refreshData(month);
  }

  async function handleUpsertBudget(e: React.FormEvent) {
    e.preventDefault();
    await apiFetch('/api/budgets', {
      method: 'POST',
      body: JSON.stringify({
        category: budgetCat,
        monthly_limit: parseFloat(budgetLimit) || 0,
      }),
    });
    await refreshData(month);
  }

  async function handleRunAiAnalyze() {
    setAiBusy(true);
    setErrorMsg('');
    try {
      await apiFetch('/api/ai/analyze', {
        method: 'POST',
        body: JSON.stringify({ month }),
      });
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    } finally {
      setAiBusy(false);
    }
  }

  async function sendPrompt(text: string) {
    if (!text.trim()) return;
    setAiBusy(true);
    setErrorMsg('');
    try {
      await apiFetch('/api/agent/chat', {
        method: 'POST',
        body: JSON.stringify({ message: text, month }),
      });
      setChatInput('');
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    } finally {
      setAiBusy(false);
    }
  }

  async function handleSendChat(e: React.FormEvent) {
    e.preventDefault();
    await sendPrompt(chatInput);
  }

  async function handleClearChat() {
    setAiBusy(true);
    try {
      await apiFetch('/api/agent/chat', { method: 'DELETE' });
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    } finally {
      setAiBusy(false);
    }
  }

  async function handleReceiptUpload(files: FileList | null) {
    if (!files || files.length === 0) return;
    setAiBusy(true);
    setErrorMsg('');
    setReceiptStatus('');
    try {
      let totalImp = 0;
      let totalSkip = 0;
      for (const file of Array.from(files)) {
        const fd = new FormData();
        fd.append('account_id', String(txAccountId || accounts[0]?.id || 0));
        fd.append('auto_save', 'true');
        fd.append('file', file);
        const res = await apiUploadFile<{ imported: number; skipped: number; source: string }>(
          '/api/agent/parse-receipt',
          fd
        );
        totalImp += res.imported;
        totalSkip += res.skipped;
      }
      setReceiptStatus(`Analyse IA terminée : ${totalImp} opération(s) ajoutée(s), ${totalSkip} doublon(s) ignoré(s).`);
      await refreshData(month);
    } catch (e: any) {
      setErrorMsg(e.message);
    } finally {
      setAiBusy(false);
      if (receiptInputRef.current) receiptInputRef.current.value = '';
    }
  }

  async function loadAdmin() {
    const data = await apiFetch<any>('/api/admin/sso');
    setAdminSso(data);
    const p = data.providers?.[0];
    if (p) setSsoCid(p.client_id || '');
    setSyncCid(data.sync_client_id || '');
  }

  async function saveAdmin(e: React.FormEvent) {
    e.preventDefault();
    await apiFetch('/api/admin/sso', {
      method: 'PUT',
      body: JSON.stringify({
        slug: 'oussamma',
        client_id: ssoCid,
        client_secret: ssoCsec || undefined,
        sync_client_id: syncCid,
        sync_client_secret: syncCsec || undefined,
      }),
    });
    setSsoCsec('');
    setSyncCsec('');
    await loadAdmin();
    await init();
  }

  const totalBalance = useMemo(
    () => accounts.reduce((acc, a) => acc + a.current_balance, 0),
    [accounts]
  );

  const filteredTx = useMemo(() => {
    const q = searchQ.trim().toLowerCase();
    return transactions.filter((t) => {
      if (filterCat && t.category !== filterCat) return false;
      if (
        q &&
        !t.label.toLowerCase().includes(q) &&
        !t.category.toLowerCase().includes(q) &&
        !t.account_name.toLowerCase().includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [transactions, searchQ, filterCat]);

  if (loading) {
    return (
      <div className="login-page">
        <div className="card">Chargement de SmartBudget...</div>
      </div>
    );
  }

  if (!user) {
    const oussammaProv = bootstrap?.sso_providers?.find((p) => p.slug === 'oussamma');
    return (
      <div className="login-page">
        <div className="login-card">
          <div className="brand" style={{ justifyContent: 'center', marginBottom: 12 }}>
            <div className="brand-badge">
              <Wallet size={18} />
            </div>
            <span>SmartBudget</span>
          </div>
          <p style={{ color: 'var(--muted)', fontSize: 14, marginBottom: 24 }}>
            Votre copilote financier façon Bankin', connecté à <strong>oussamma.tn</strong>
          </p>

          {errorMsg && (
            <div className="card" style={{ background: 'var(--danger-soft)', color: 'var(--danger)', marginBottom: 16, fontSize: 13 }}>
              {errorMsg}
            </div>
          )}

          <button
            className="btn btn-primary"
            style={{ width: '100%', justifyContent: 'center', padding: '12px 18px', fontSize: 15 }}
            onClick={() => startSsoLogin('oussamma')}
          >
            <ShieldCheck size={18} />
            Se connecter avec oussamma.tn SSO
          </button>

          {!oussammaProv?.configured && (
            <p style={{ fontSize: 12, color: 'var(--warning)', marginTop: 12 }}>
              Client OIDC non encore configuré dans l'environnement.
            </p>
          )}

          {bootstrap?.allow_dev_sandbox && (
            <button
              className="btn btn-secondary"
              style={{ width: '100%', justifyContent: 'center', marginTop: 10 }}
              onClick={handleDevLogin}
            >
              Connexion Sandbox (Dev)
            </button>
          )}
        </div>
      </div>
    );
  }

  const latestReport = reports[0];

  return (
    <div className="app-shell">
      <header className="topbar">
        <div className="brand">
          <div className="brand-badge">
            <Wallet size={18} />
          </div>
          <div>
            <div>SmartBudget · Agent IA</div>
            <div style={{ fontSize: 11, color: 'var(--muted)', fontWeight: 500, display: 'flex', alignItems: 'center', gap: 6 }}>
              <span className={`status-dot ${bootstrap?.ai_enabled ? '' : 'offline'}`} />
              <span>
                budget.oussamma.tn ·{' '}
                {bootstrap?.ai_enabled
                  ? `IA ${bootstrap.ai_provider} (${bootstrap.ai_model || 'auto'})`
                  : 'Sync IA oussamma.tn'}
              </span>
            </div>
          </div>
        </div>

        <nav className="nav-tabs">
          <button className={`tab-btn ${tab === 'ai' ? 'active' : ''}`} onClick={() => setTab('ai')}>
            <Bot size={15} /> Agent IA
          </button>
          <button className={`tab-btn ${tab === 'dashboard' ? 'active' : ''}`} onClick={() => setTab('dashboard')}>
            <PieChart size={15} /> Synthèse
          </button>
          <button className={`tab-btn ${tab === 'transactions' ? 'active' : ''}`} onClick={() => setTab('transactions')}>
            <List size={15} /> Opérations & Import
          </button>
          <button className={`tab-btn ${tab === 'budgets' ? 'active' : ''}`} onClick={() => setTab('budgets')}>
            <CreditCard size={15} /> Comptes & Budgets
          </button>
          {(user.role === 'super-admin' || user.role === 'admin') && (
            <button
              className={`tab-btn ${tab === 'admin' ? 'active' : ''}`}
              onClick={() => {
                setTab('admin');
                loadAdmin().catch(() => {});
              }}
            >
              <Settings size={15} /> Admin
            </button>
          )}
        </nav>

        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <input
            type="month"
            className="input"
            style={{ width: 150, padding: '6px 10px', fontSize: 13 }}
            value={month}
            onChange={(e) => setMonth(e.target.value)}
          />
          <button
            className="btn btn-secondary"
            onClick={() => {
              setToken('');
              setUser(null);
            }}
            title="Déconnexion"
          >
            <LogOut size={15} />
          </button>
        </div>
      </header>

      <main className="main-content">
        {errorMsg && (
          <div className="card" style={{ background: 'var(--danger-soft)', color: 'var(--danger)', marginBottom: 16 }}>
            {errorMsg}
          </div>
        )}

        {tab === 'dashboard' && (
          <>
            <div className="account-cards">
              {accounts.map((a) => (
                <div key={a.id} className="account-card">
                  <div>
                    <div style={{ fontSize: 12, color: 'var(--muted)', fontWeight: 600 }}>{a.bank || 'Banque'}</div>
                    <div style={{ fontWeight: 700, fontSize: 15 }}>{a.name}</div>
                  </div>
                  <div className={a.current_balance >= 0 ? 'pos' : 'neg'} style={{ fontWeight: 800, fontSize: 18 }}>
                    {fmtEur(a.current_balance)}
                  </div>
                </div>
              ))}
            </div>

            <div className="grid-4">
              <div className="card">
                <div className="kpi-label">Patrimoine liquide</div>
                <div className={`kpi-value ${totalBalance >= 0 ? 'pos' : 'neg'}`}>{fmtEur(totalBalance)}</div>
              </div>
              <div className="card">
                <div className="kpi-label">Entrées ({month})</div>
                <div className="kpi-value pos">
                  <TrendingUp size={18} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                  {fmtEur(summary?.income_total || 0)}
                </div>
              </div>
              <div className="card">
                <div className="kpi-label">Sorties ({month})</div>
                <div className="kpi-value neg">
                  <TrendingDown size={18} style={{ verticalAlign: 'middle', marginRight: 6 }} />
                  {fmtEur(summary?.expense_total || 0)}
                </div>
                <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 4 }}>
                  dont charges fixes : {fmtEur(summary?.recurring_total || 0)}
                </div>
              </div>
              <div className="card">
                <div className="kpi-label">Reste à vivre / Cashflow</div>
                <div className={`kpi-value ${(summary?.net_cashflow || 0) >= 0 ? 'pos' : 'neg'}`}>
                  {fmtEur(summary?.net_cashflow || 0)}
                </div>
              </div>
            </div>

            <div className="grid-2">
              <div className="card">
                <h3 style={{ marginTop: 0 }}>Répartition par catégorie</h3>
                <div className="donut-wrap">
                  <DonutChart items={summary?.by_category || []} total={summary?.expense_total || 0} />
                  <div style={{ flex: 1, minWidth: 200 }}>
                    {summary?.by_category?.length ? (
                      summary.by_category.slice(0, 8).map((c) => {
                        const pct = summary.expense_total > 0 ? (c.amount / summary.expense_total) * 100 : 0;
                        return (
                          <div
                            key={c.category}
                            style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10, cursor: 'pointer', fontSize: 13 }}
                            onClick={() => {
                              setFilterCat(c.category);
                              setTab('transactions');
                            }}
                          >
                            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
                              <CategoryIcon category={c.category} size={14} />
                              <strong>{c.category}</strong>
                            </span>
                            <span className="tabular">
                              {fmtEur(c.amount)} <span style={{ color: 'var(--muted)' }}>({pct.toFixed(0)}%)</span>
                            </span>
                          </div>
                        );
                      })
                    ) : (
                      <p style={{ color: 'var(--muted)', fontSize: 14 }}>
                        Importez un relevé PDF (Société Générale ou Revolut) dans « Opérations & Import ».
                      </p>
                    )}
                  </div>
                </div>
              </div>

              <div className="card">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10 }}>
                  <h3 style={{ margin: 0 }}>Coach Bankin' & Alertes</h3>
                  <button className="btn btn-primary" onClick={handleRunAiAnalyze} disabled={aiBusy}>
                    <Sparkles size={15} /> {aiBusy ? 'Analyse...' : 'Audit IA'}
                  </button>
                </div>

                {summary?.coach_tips?.map((tip, idx) => (
                  <div key={idx} className="coach-alert">
                    <AlertTriangle size={16} style={{ flexShrink: 0, marginTop: 2 }} />
                    <span>{tip}</span>
                  </div>
                ))}

                {latestReport ? (
                  <div style={{ marginTop: 10 }}>
                    <span className="pill" style={{ background: 'var(--accent-soft)', color: 'var(--accent)', fontSize: 13 }}>
                      Score santé : {latestReport.score}/100
                    </span>
                    <p style={{ fontSize: 13, lineHeight: 1.5, marginTop: 8 }}>{latestReport.summary}</p>
                  </div>
                ) : (
                  <p style={{ color: 'var(--muted)', fontSize: 13 }}>
                    Lancez un Audit IA pour obtenir des recommandations personnalisées sur vos dépenses.
                  </p>
                )}
              </div>
            </div>
          </>
        )}

        {tab === 'transactions' && (
          <>
            <div className="card" style={{ marginBottom: 16 }}>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 10, marginBottom: 12 }}>
                <h3 style={{ margin: 0 }}>Importer vos relevés bancaires (PDF ou CSV)</h3>
                <select
                  className="select"
                  style={{ maxWidth: 260 }}
                  value={txAccountId}
                  onChange={(e) => setTxAccountId(Number(e.target.value))}
                >
                  {accounts.map((a) => (
                    <option key={a.id} value={a.id}>Compte cible : {a.name} ({a.bank})</option>
                  ))}
                </select>
              </div>

              <div
                className={`dropzone ${dragging ? 'drag' : ''}`}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragging(true);
                }}
                onDragLeave={() => setDragging(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  setDragging(false);
                  handleFilesUpload(e.dataTransfer.files);
                }}
                onClick={() => fileInputRef.current?.click()}
              >
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".pdf,.csv,.txt"
                  multiple
                  style={{ display: 'none' }}
                  onChange={(e) => handleFilesUpload(e.target.files)}
                />
                <FileText size={28} style={{ color: 'var(--accent)', marginBottom: 8 }} />
                <div style={{ fontWeight: 700, fontSize: 15 }}>
                  {uploading ? 'Importation et catégorisation en cours...' : 'Glissez-déposez vos relevés PDF / CSV ici'}
                </div>
                <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 4 }}>
                  Compatible PDF Société Générale, PDF Revolut EUR & exports CSV (déduplication automatique)
                </div>
              </div>

              {importStatus && (
                <div style={{ marginTop: 10, padding: '10px 14px', borderRadius: 10, background: 'var(--success-soft)', color: 'var(--success)', fontSize: 13, fontWeight: 600 }}>
                  {importStatus}
                </div>
              )}

              <details style={{ marginTop: 12 }}>
                <summary style={{ cursor: 'pointer', fontSize: 13, color: 'var(--muted)', fontWeight: 600 }}>
                  Ou coller des lignes CSV manuellement
                </summary>
                <textarea
                  className="textarea"
                  style={{ marginTop: 8 }}
                  rows={3}
                  placeholder="01/12/2026 ; VIR RECU AKKODIS ; 2974,96"
                  value={importText}
                  onChange={(e) => setImportText(e.target.value)}
                />
                <button className="btn btn-secondary" style={{ marginTop: 8 }} onClick={handleImportText} disabled={!importText.trim()}>
                  <Upload size={15} /> Importer le texte
                </button>
              </details>
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0 }}>Ajouter une opération manuelle</h3>
              <form onSubmit={handleAddTx}>
                <div className="form-row">
                  <input type="date" className="input" value={txDate} onChange={(e) => setTxDate(e.target.value)} required />
                  <select className="select" value={txAccountId} onChange={(e) => setTxAccountId(Number(e.target.value))}>
                    {accounts.map((a) => (
                      <option key={a.id} value={a.id}>{a.name} ({a.bank})</option>
                    ))}
                  </select>
                  <input className="input" placeholder="Libellé (ex: Lidl, Loyer...)" value={txLabel} onChange={(e) => setTxLabel(e.target.value)} required />
                  <input className="input" type="number" step="0.01" placeholder="Montant €" value={txAmount} onChange={(e) => setTxAmount(e.target.value)} required />
                  <select className="select" value={txType} onChange={(e) => setTxType(e.target.value as any)}>
                    <option value="expense">Dépense</option>
                    <option value="income">Revenu</option>
                    <option value="transfer">Transfert interne</option>
                  </select>
                  <select className="select" value={txCat} onChange={(e) => setTxCat(e.target.value)}>
                    <option value="">Auto-catégorie</option>
                    {CATEGORIES.map((c) => <option key={c} value={c}>{c}</option>)}
                  </select>
                </div>
                <button className="btn btn-primary" type="submit"><Plus size={15} /> Ajouter</button>
              </form>
            </div>

            <div className="card">
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12, gap: 10, flexWrap: 'wrap' }}>
                <h3 style={{ margin: 0 }}>Opérations ({filteredTx.length})</h3>
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <select className="select" style={{ width: 190 }} value={filterCat} onChange={(e) => setFilterCat(e.target.value)}>
                    <option value="">Toutes catégories</option>
                    {CATEGORIES.map((c) => <option key={c} value={c}>{c}</option>)}
                  </select>
                  <input
                    className="input"
                    style={{ width: 200 }}
                    placeholder="Rechercher..."
                    value={searchQ}
                    onChange={(e) => setSearchQ(e.target.value)}
                  />
                  <button
                    className="btn btn-secondary"
                    onClick={async () => {
                      await apiFetch('/api/transactions/reclassify', { method: 'POST' });
                      await refreshData(month);
                    }}
                    title="Recatégoriser toutes les opérations"
                  >
                    <RefreshCw size={14} /> Recatégoriser
                  </button>
                  <button
                    className="btn btn-danger"
                    onClick={async () => {
                      if (!confirm('Supprimer toutes vos opérations pour réimporter proprement ?')) return;
                      await apiFetch('/api/transactions/reset', { method: 'POST' });
                      await refreshData(month);
                    }}
                  >
                    <Trash2 size={14} /> Tout effacer
                  </button>
                </div>
              </div>
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>Date</th>
                      <th>Compte</th>
                      <th>Libellé</th>
                      <th>Catégorie</th>
                      <th>Montant</th>
                      <th></th>
                    </tr>
                  </thead>
                  <tbody>
                    {filteredTx.map((t) => (
                      <tr key={t.id}>
                        <td style={{ whiteSpace: 'nowrap' }}>{t.tx_date}</td>
                        <td>{t.account_name}</td>
                        <td>{t.label}</td>
                        <td>
                          <span className="cat-badge">
                            <CategoryIcon category={t.category} size={12} /> {t.category}
                          </span>
                        </td>
                        <td className={t.tx_type === 'income' ? 'pos' : t.tx_type === 'expense' ? 'neg' : ''} style={{ fontWeight: 700, whiteSpace: 'nowrap' }}>
                          {t.tx_type === 'income' ? '+' : t.tx_type === 'expense' ? '-' : ''}
                          {fmtEur(t.amount)}
                        </td>
                        <td>
                          <button className="btn btn-danger" style={{ padding: '4px 8px' }} onClick={() => handleDeleteTx(t.id)}>
                            <Trash2 size={13} />
                          </button>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          </>
        )}

        {tab === 'budgets' && (
          <div className="grid-2">
            <div className="card">
              <h3 style={{ marginTop: 0 }}>Comptes bancaires</h3>
              {accounts.map((a) => (
                <div key={a.id} style={{ display: 'flex', justifyContent: 'space-between', padding: '12px 0', borderBottom: '1px solid var(--border)' }}>
                  <div>
                    <strong>{a.name}</strong>
                    <div style={{ fontSize: 12, color: 'var(--muted)' }}>
                      {a.bank} · Découvert autorisé {fmtEur(a.overdraft_limit)}
                    </div>
                  </div>
                  <div className={`tabular ${a.current_balance >= 0 ? 'pos' : 'neg'}`} style={{ fontWeight: 700, fontSize: 16 }}>
                    {fmtEur(a.current_balance)}
                  </div>
                </div>
              ))}
              <form onSubmit={handleAddAccount} style={{ marginTop: 16 }}>
                <div className="form-row">
                  <input className="input" placeholder="Nom du compte" value={newAccName} onChange={(e) => setNewAccName(e.target.value)} required />
                  <input className="input" placeholder="Banque (ex: SG, Revolut)" value={newAccBank} onChange={(e) => setNewAccBank(e.target.value)} />
                  <input className="input" type="number" step="0.01" placeholder="Solde initial" value={newAccInit} onChange={(e) => setNewAccInit(e.target.value)} />
                  <input className="input" type="number" step="0.01" placeholder="Découvert autorisé" value={newAccOverdraft} onChange={(e) => setNewAccOverdraft(e.target.value)} />
                </div>
                <button className="btn btn-primary" type="submit"><Plus size={15} /> Ajouter un compte</button>
              </form>
            </div>

            <div className="card">
              <h3 style={{ marginTop: 0 }}>Budgets mensuels ({month})</h3>
              {summary?.budgets?.map((b) => {
                const pct = b.monthly_limit > 0 ? Math.min(100, (b.spent / b.monthly_limit) * 100) : 0;
                const over = b.spent > b.monthly_limit;
                return (
                  <div key={b.id} style={{ marginBottom: 14 }}>
                    <div style={{ display: 'flex', justifyContent: 'space-between', fontSize: 13 }}>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
                        <CategoryIcon category={b.category} size={14} /> <strong>{b.category}</strong>
                      </span>
                      <span className={`tabular ${over ? 'neg' : ''}`}>{fmtEur(b.spent)} / {fmtEur(b.monthly_limit)}</span>
                    </div>
                    <div className="progress-track">
                      <div className="progress-fill" style={{ width: `${pct}%`, background: over ? 'var(--danger)' : 'var(--accent)' }} />
                    </div>
                  </div>
                );
              })}
              <form onSubmit={handleUpsertBudget} style={{ marginTop: 16, display: 'flex', gap: 8 }}>
                <select className="select" value={budgetCat} onChange={(e) => setBudgetCat(e.target.value)}>
                  {CATEGORIES.map((c) => <option key={c} value={c}>{c}</option>)}
                </select>
                <input className="input" type="number" step="10" value={budgetLimit} onChange={(e) => setBudgetLimit(e.target.value)} />
                <button className="btn btn-primary" type="submit">Définir</button>
              </form>
            </div>
          </div>
        )}

        {tab === 'ai' && (
          <div className="grid-2">
            <div className="card">
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 10 }}>
                <div>
                  <h3 style={{ margin: 0, display: 'flex', alignItems: 'center', gap: 8 }}>
                    <Bot size={18} /> Agent Dépenses IA
                  </h3>
                  <div style={{ fontSize: 11, color: 'var(--muted)', marginTop: 2 }}>
                    {bootstrap?.ai_enabled
                      ? `Connecté à oussamma.tn · ${bootstrap.ai_provider} (${bootstrap.ai_model || 'auto'})`
                      : bootstrap?.ecosystem_source || 'Synchronisation oussamma.tn'}
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  <input
                    ref={receiptInputRef}
                    type="file"
                    accept="image/*,.pdf,.csv,.txt"
                    multiple
                    style={{ display: 'none' }}
                    onChange={(e) => handleReceiptUpload(e.target.files)}
                  />
                  <button
                    className="btn btn-secondary"
                    type="button"
                    disabled={aiBusy}
                    onClick={() => receiptInputRef.current?.click()}
                    title="Scanner un ticket (photo) ou importer un relevé PDF/CSV"
                  >
                    <Camera size={15} /> Ticket / PDF
                  </button>
                  {chatMsgs.length > 0 && (
                    <button
                      className="btn btn-secondary"
                      type="button"
                      disabled={aiBusy}
                      onClick={handleClearChat}
                      title="Effacer la conversation"
                    >
                      <Trash2 size={14} />
                    </button>
                  )}
                </div>
              </div>

              {receiptStatus && (
                <div className="pill" style={{ background: 'var(--accent-soft)', color: 'var(--accent)', marginBottom: 10, display: 'block' }}>
                  {receiptStatus}
                </div>
              )}

              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginBottom: 12 }}>
                {[
                  "J'ai dépensé 24,50€ chez Carrefour",
                  'Fixe un budget Courses de 400€',
                  'Analyse mes dépenses du mois',
                  'Où puis-je économiser ?',
                ].map((q) => (
                  <button
                    key={q}
                    type="button"
                    className="chip-btn"
                    disabled={aiBusy}
                    onClick={() => sendPrompt(q)}
                  >
                    {q}
                  </button>
                ))}
              </div>

              <div className="chat-box">
                {chatMsgs.length === 0 && (
                  <div style={{ color: 'var(--muted)', fontSize: 13 }}>
                    Dites-moi ce que vous avez dépensé, demandez un budget, ou importez un ticket/relevé PDF. L'agent agit directement sur vos comptes.
                  </div>
                )}
                {chatMsgs.map((m) => (
                  <div key={m.id} className={`chat-msg ${m.role}`}>
                    <div style={{ whiteSpace: 'pre-wrap' }}>{m.content}</div>
                    {m.actions && m.actions.length > 0 && (
                      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 8 }}>
                        {m.actions.map((act, i) => (
                          <span key={i} className="pill" style={{ fontSize: 11 }}>
                            <CheckCircle2 size={12} /> {act.summary}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                ))}
                {aiBusy && (
                  <div className="chat-msg assistant">
                    <div className="typing-dots" aria-label="L'agent réfléchit">
                      <span />
                      <span />
                      <span />
                    </div>
                  </div>
                )}
              </div>

              <form onSubmit={handleSendChat} style={{ display: 'flex', gap: 8 }}>
                <input
                  className="input"
                  placeholder="Ex: J'ai payé 18€ de resto ce midi, ou Analyse mes dépenses..."
                  value={chatInput}
                  onChange={(e) => setChatInput(e.target.value)}
                />
                <button className="btn btn-primary" type="submit" disabled={aiBusy}>
                  <Send size={15} />
                </button>
              </form>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
              <div className="card">
                <h3 style={{ marginTop: 0, marginBottom: 12 }}>Situation & Alertes ({month})</h3>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 10, marginBottom: 14 }}>
                  <div style={{ padding: 12, background: 'var(--surface-2)', borderRadius: 12 }}>
                    <div className="kpi-label">Revenus</div>
                    <div className="pos tabular" style={{ fontWeight: 800, fontSize: 17, marginTop: 4 }}>
                      {fmtEur(summary?.income_total || 0)}
                    </div>
                  </div>
                  <div style={{ padding: 12, background: 'var(--surface-2)', borderRadius: 12 }}>
                    <div className="kpi-label">Dépenses</div>
                    <div className="neg tabular" style={{ fontWeight: 800, fontSize: 17, marginTop: 4 }}>
                      {fmtEur(summary?.expense_total || 0)}
                    </div>
                  </div>
                  <div style={{ padding: 12, background: 'var(--surface-2)', borderRadius: 12 }}>
                    <div className="kpi-label">Solde net</div>
                    <div className={`tabular ${(summary?.net_cashflow || 0) >= 0 ? 'pos' : 'neg'}`} style={{ fontWeight: 800, fontSize: 17, marginTop: 4 }}>
                      {fmtEur(summary?.net_cashflow || 0)}
                    </div>
                  </div>
                </div>

                {alerts.length === 0 ? (
                  <div style={{ fontSize: 13, color: 'var(--muted)' }}>
                    Aucune alerte critique détectée pour {month}.
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {alerts.map((al, idx) => (
                      <div
                        key={idx}
                        style={{
                          padding: '10px 12px',
                          borderRadius: 10,
                          fontSize: 13,
                          background: al.level === 'danger' ? 'var(--danger-soft)' : 'var(--surface-2)',
                          borderLeft: `3px solid ${al.level === 'danger' ? 'var(--danger)' : al.level === 'warning' ? '#F59E0B' : 'var(--accent)'}`,
                        }}
                      >
                        <strong>{al.title}</strong>
                        <div style={{ fontSize: 12, color: 'var(--muted)', marginTop: 2 }}>{al.detail}</div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="card">
                <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 12 }}>
                  <h3 style={{ margin: 0 }}>Audit financier IA ({month})</h3>
                  <button className="btn btn-primary" onClick={handleRunAiAnalyze} disabled={aiBusy}>
                    <Sparkles size={15} /> {aiBusy ? 'Analyse...' : 'Générer rapport'}
                  </button>
                </div>
                {reports.length === 0 && (
                  <div style={{ fontSize: 13, color: 'var(--muted)' }}>
                    Cliquez sur « Générer rapport » pour obtenir un score santé financière et un plan d'économies.
                  </div>
                )}
                {reports.slice(0, 3).map((r) => (
                  <div key={r.id} style={{ padding: 14, background: 'var(--surface-2)', borderRadius: 12, marginBottom: 12 }}>
                    <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 6 }}>
                      <strong>Mois {r.month}</strong>
                      <span className="pill" style={{ background: 'var(--accent-soft)', color: 'var(--accent)' }}>
                        Score {r.score}/100
                      </span>
                    </div>
                    <p style={{ fontSize: 13, margin: '6px 0' }}>{r.summary}</p>
                    {r.report_json?.recommendations?.length ? (
                      <ul style={{ fontSize: 13, paddingLeft: 18, margin: '8px 0 0' }}>
                        {r.report_json.recommendations.map((rec, idx) => <li key={idx}>{rec}</li>)}
                      </ul>
                    ) : null}
                  </div>
                ))}
              </div>
            </div>
          </div>
        )}

        {tab === 'admin' && (
          <div className="card">
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <h3 style={{ marginTop: 0 }}>Configuration SSO & IA oussamma.tn</h3>
              <button className="btn btn-secondary" onClick={() => apiFetch('/api/admin/sync', { method: 'POST' }).then(() => loadAdmin())}>
                <RefreshCw size={15} /> Forcer Sync
              </button>
            </div>
            {adminSso && (
              <p style={{ fontSize: 13, color: 'var(--muted)' }}>
                Source : {adminSso.ecosystem_sync?.source} · IA active : {adminSso.ecosystem_sync?.ai_enabled ? `${adminSso.ecosystem_sync.ai_provider} (${adminSso.ecosystem_sync.ai_model})` : 'Non'}
                <br />
                Redirect URI OIDC : <code>{adminSso.providers?.[0]?.redirect_uri}</code>
              </p>
            )}
            <form onSubmit={saveAdmin} style={{ marginTop: 14 }}>
              <div className="form-row">
                <input className="input" placeholder="OUSSAMMA_SSO_CLIENT_ID" value={ssoCid} onChange={(e) => setSsoCid(e.target.value)} />
                <input className="input" type="password" placeholder="OUSSAMMA_SSO_CLIENT_SECRET (laisser vide si inchangé)" value={ssoCsec} onChange={(e) => setSsoCsec(e.target.value)} />
              </div>
              <div className="form-row">
                <input className="input" placeholder="OUSSAMMA_SYNC_CLIENT_ID" value={syncCid} onChange={(e) => setSyncCid(e.target.value)} />
                <input className="input" type="password" placeholder="OUSSAMMA_SYNC_CLIENT_SECRET" value={syncCsec} onChange={(e) => setSyncCsec(e.target.value)} />
              </div>
              <button className="btn btn-primary" type="submit">Enregistrer & Synchroniser</button>
            </form>
          </div>
        )}
      </main>
    </div>
  );
}
