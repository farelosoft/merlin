from facturas.config import FACTURAS_DIR


def listar(usuario):
    """Nombres de las facturas del usuario."""
    return sorted(f.nombre for f in usuario.facturas)
