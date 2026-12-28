# SmartBudget (`budget.oussamma.tn`)

Application de gestion des dépenses et d'analyse financière assistée par IA, intégrée à l'écosystème **`oussamma.tn`** (SSO OIDC + Synchronisation Thème & IA).

## Stack Technique
- **Backend (`backend/`)** : Rust (`Axum 0.8` + `SQLite WAL` + chiffrement `AES-256-GCM`)
- **Frontend (`frontend/`)** : React 19 + TypeScript + Vite
- **Déploiement** : Docker multi-stage (`Dockerfile`, `docker-compose.yml`) sur **Coolify** (`https://budget.oussamma.tn`)

## Variables d'environnement Coolify
- `PORT=8099`
- `PUBLIC_BASE_URL=https://budget.oussamma.tn`
- `OUSSAMMA_BASE_URL=https://oussamma.tn`
- `JWT_SECRET` (clé >= 32 caractères)
- `OUSSAMMA_SSO_CLIENT_ID` / `OUSSAMMA_SSO_CLIENT_SECRET` (client OIDC `budget.oussamma.tn` sur `oussamma.tn`)
- `OUSSAMMA_SYNC_CLIENT_ID` / `OUSSAMMA_SYNC_CLIENT_SECRET` (client Sync IA & thème sur `oussamma.tn`)
- `SUPERADMIN_EMAIL=oussama@oussamma.tn`
