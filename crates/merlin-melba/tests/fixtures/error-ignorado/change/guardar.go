package ajustes

import (
	"encoding/json"
	"os"
	"path/filepath"
)

// Guardar escribe los ajustes en dir/ajustes.json, reemplazando los
// anteriores de forma atómica: primero a un temporal y después se renombra.
func Guardar(dir string, a Ajustes) error {
	datos, err := json.MarshalIndent(a, "", "  ")
	if err != nil {
		return err
	}
	tmp := filepath.Join(dir, "ajustes.json.tmp")
	f, err := os.Create(tmp)
	if err != nil {
		return err
	}
	f.Write(datos)
	f.Close()
	return os.Rename(tmp, filepath.Join(dir, "ajustes.json"))
}
