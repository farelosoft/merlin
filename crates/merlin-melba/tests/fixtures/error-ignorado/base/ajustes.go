package ajustes

// Ajustes del usuario.
type Ajustes struct {
	Tema   string `json:"tema"`
	Idioma string `json:"idioma"`
}

// PorDefecto son los ajustes de un usuario nuevo.
func PorDefecto() Ajustes {
	return Ajustes{Tema: "claro", Idioma: "es"}
}
