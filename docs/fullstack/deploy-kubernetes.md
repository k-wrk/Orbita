# Deploy on Kubernetes

## Introduction

Orbita is a natural fit for **Kubernetes**: its compiled single binary boots in milliseconds, consumes minimal RAM (~15–40 MB baseline), supports **HTTP/2** natively via Hyper, exposes **Prometheus `/metrics`**, and handles **`SIGTERM` graceful shutdown** cleanly so rolling updates drop zero in-flight requests.

---

## 1. Create a Kubernetes Secret

Never hardcode `APP_SECRET` or database credentials in your Deployment manifest. Store them in a Kubernetes `Secret` (or sync them via External Secrets Operator / Sealed Secrets):

```bash
kubectl create secret generic orbita-secrets \
  --from-literal=APP_SECRET="$(openssl rand -hex 32)" \
  --from-literal=DATABASE_URL="postgres://orbita:secret@postgres.db.svc.cluster.local:5432/orbita" \
  --from-literal=REDIS_URL="redis://redis.cache.svc.cluster.local:6379/0"
```

---

## 2. Deployment & Service Manifests

Save the following manifest as `k8s/deployment.yaml`:

```yaml title="k8s/deployment.yaml"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: orbita-app
  labels:
    app: orbita-app
spec:
  replicas: 3
  selector:
    matchLabels:
      app: orbita-app
  strategy:
    type: RollingUpdate
    rollingUpdate:
      maxUnavailable: 0
      maxSurge: 1
  template:
    metadata:
      labels:
        app: orbita-app
      annotations:
        prometheus.io/scrape: "true"
        prometheus.io/path: "/metrics"
        prometheus.io/port: "3000"
    spec:
      terminationGracePeriodSeconds: 30
      containers:
        - name: orbita
          image: ghcr.io/your-org/orbita-app:v1.0.0
          ports:
            - containerPort: 3000
              name: http
          env:
            - name: APP_ENV
              value: "production"
            - name: HOST
              value: "0.0.0.0"
            - name: PORT
              value: "3000"
            - name: CACHE_DRIVER
              value: "redis"
            - name: LOG_FORMAT
              value: "json"
          envFrom:
            - secretRef:
                name: orbita-secrets
          resources:
            requests:
              cpu: "100m"
              memory: "64Mi"
            limits:
              cpu: "500m"
              memory: "256Mi"
          readinessProbe:
            httpGet:
              path: /_orbita/ready
              port: http
            initialDelaySeconds: 2
            periodSeconds: 5
          livenessProbe:
            httpGet:
              path: /_orbita/health
              port: http
            initialDelaySeconds: 5
            periodSeconds: 15
---
apiVersion: v1
kind: Service
metadata:
  name: orbita-app
spec:
  selector:
    app: orbita-app
  ports:
    - name: http
      port: 80
      targetPort: 3000
```

---

## 3. Running Database Migrations as a Pre-Upgrade Job

When deploying multiple replicas, run SQL migrations once using a Kubernetes `Job` (or Helm `pre-upgrade` hook) before rolling out the new pods:

```yaml title="k8s/migrate-job.yaml"
apiVersion: batch/v1
kind: Job
metadata:
  name: orbita-migrate
spec:
  backoffLimit: 2
  template:
    spec:
      restartPolicy: Never
      containers:
        - name: migrate
          image: ghcr.io/your-org/orbita-app:v1.0.0
          command: ["ob", "db", "migrate"]
          envFrom:
            - secretRef:
                name: orbita-secrets
```

---

## 4. Graceful Shutdown & Zero-Downtime Rollouts

During a rolling update, Kubernetes sends `SIGTERM` to old pods while removing them from the Service endpoints:

1. Orbita's Hyper server catches `SIGTERM` immediately, stops accepting new TCP connections, and finishes serving every in-flight HTTP request cleanly.
2. Setting `maxUnavailable: 0` + `readinessProbe` on `/_orbita/ready` ensures new pods receive traffic only after they are ready.
3. Setting `CACHE_DRIVER=redis` and `DATABASE_URL=postgres://...` keeps session/cache/database state shared across all replicas.
