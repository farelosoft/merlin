import os

# Carpeta donde se guardan las facturas generadas.
FACTURAS_DIR = os.environ.get("FACTURAS_DIR", "/srv/facturas")
