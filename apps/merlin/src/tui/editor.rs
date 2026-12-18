//! La caja de texto: un `String` con cursor, varias líneas y las teclas de
//! siempre (←/→, Home/End, ctrl-u, ctrl-w). No sabe de teclas ni de la
//! terminal: `App` traduce las teclas a estas operaciones.

use unicode_width::UnicodeWidthChar;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Editor {
    text: String,
    /// Posición del cursor en bytes, siempre en un límite de carácter.
    cur: usize,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Reemplaza todo el texto y deja el cursor al final.
    pub fn set(&mut self, text: &str) {
        self.text = text.to_owned();
        self.cur = self.text.len();
    }

    /// Devuelve el texto y deja la caja vacía.
    pub fn take(&mut self) -> String {
        self.cur = 0;
        std::mem::take(&mut self.text)
    }

    pub fn insert(&mut self, c: char) {
        self.text.insert(self.cur, c);
        self.cur += c.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        self.text.insert_str(self.cur, s);
        self.cur += s.len();
    }

    pub fn backspace(&mut self) {
        if let Some(c) = self.before().chars().next_back() {
            self.cur -= c.len_utf8();
            self.text.remove(self.cur);
        }
    }

    pub fn delete(&mut self) {
        if self.cur < self.text.len() {
            self.text.remove(self.cur);
        }
    }

    pub fn left(&mut self) {
        if let Some(c) = self.before().chars().next_back() {
            self.cur -= c.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if let Some(c) = self.after().chars().next() {
            self.cur += c.len_utf8();
        }
    }

    /// Al principio de la línea del cursor.
    pub fn home(&mut self) {
        self.cur = self.line_start();
    }

    /// Al final de la línea del cursor.
    pub fn end(&mut self) {
        self.cur += self.after().find('\n').unwrap_or(self.after().len());
    }

    /// ctrl-u: borra desde el principio de la línea hasta el cursor; al
    /// principio de una línea, borra el salto que la une con la anterior.
    pub fn kill_line(&mut self) {
        let start = self.line_start();
        if start == self.cur {
            self.backspace();
            return;
        }
        self.text.replace_range(start..self.cur, "");
        self.cur = start;
    }

    /// ctrl-w: borra la palabra antes del cursor (y los espacios que la
    /// siguen).
    pub fn kill_word(&mut self) {
        let before = self.before();
        let trimmed = before.trim_end_matches([' ', '\t']);
        let start = trimmed.rfind(char::is_whitespace).map_or(0, |i| {
            i + trimmed[i..].chars().next().map_or(1, char::len_utf8)
        });
        // Al principio de una línea no hay palabra: se lleva el salto.
        let start = if start == self.cur {
            self.cur.saturating_sub(1)
        } else {
            start
        };
        let start = self.floor(start);
        self.text.replace_range(start..self.cur, "");
        self.cur = start;
    }

    /// Sube una línea, en la misma columna o la última que haya. `false`
    /// si ya estaba en la primera.
    pub fn up(&mut self) -> bool {
        let start = self.line_start();
        if start == 0 {
            return false;
        }
        let col = self.text[start..self.cur].chars().count();
        let prev_start = self.text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        self.cur = advance(&self.text, prev_start, col, start - 1);
        true
    }

    /// Baja una línea. `false` si ya estaba en la última.
    pub fn down(&mut self) -> bool {
        let Some(nl) = self.after().find('\n').map(|i| self.cur + i) else {
            return false;
        };
        let col = self.text[self.line_start()..self.cur].chars().count();
        let next_start = nl + 1;
        let next_end = self.text[next_start..]
            .find('\n')
            .map_or(self.text.len(), |i| next_start + i);
        self.cur = advance(&self.text, next_start, col, next_end);
        true
    }

    pub fn lines(&self) -> usize {
        self.text.split('\n').count()
    }

    /// El texto partido en filas de `width` celdas (se corta por carácter)
    /// y dónde cae el cursor: (fila, columna en celdas).
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let width = width.max(1);
        let mut rows = vec![String::new()];
        let mut w = 0;
        let mut cursor = (0, 0);
        for (i, c) in self.text.char_indices() {
            if i == self.cur {
                cursor = (rows.len() - 1, w);
            }
            if c == '\n' {
                rows.push(String::new());
                w = 0;
                continue;
            }
            let cw = c.width().unwrap_or(0);
            if w + cw > width {
                rows.push(String::new());
                w = 0;
            }
            if let Some(r) = rows.last_mut() {
                r.push(c);
            }
            w += cw;
        }
        if self.cur == self.text.len() {
            // El cursor al final de una fila llena pasa a la siguiente.
            if w >= width {
                rows.push(String::new());
                w = 0;
            }
            cursor = (rows.len() - 1, w);
        }
        (rows, cursor)
    }

    /// alt-←: al principio de la palabra anterior.
    pub fn word_left(&mut self) {
        let trimmed = self.before().trim_end_matches(char::is_whitespace);
        self.cur = trimmed.rfind(char::is_whitespace).map_or(0, |i| {
            i + trimmed[i..].chars().next().map_or(1, char::len_utf8)
        });
    }

    /// alt-→: al final de la palabra siguiente.
    pub fn word_right(&mut self) {
        let after = self.after();
        let lead = after.len() - after.trim_start_matches(char::is_whitespace).len();
        let word = after[lead..]
            .find(char::is_whitespace)
            .unwrap_or(after.len() - lead);
        self.cur += lead + word;
    }

    /// El texto antes y después del cursor.
    pub fn parts(&self) -> (&str, &str) {
        (self.before(), self.after())
    }

    fn before(&self) -> &str {
        &self.text[..self.cur]
    }

    fn after(&self) -> &str {
        &self.text[self.cur..]
    }

    fn line_start(&self) -> usize {
        self.before().rfind('\n').map_or(0, |i| i + 1)
    }

    /// El límite de carácter en o antes de `i`.
    fn floor(&self, mut i: usize) -> usize {
        while !self.text.is_char_boundary(i) {
            i -= 1;
        }
        i
    }
}

/// `col` caracteres desde `from`, sin pasar de `limit`.
fn advance(text: &str, from: usize, col: usize, limit: usize) -> usize {
    text[from..limit]
        .char_indices()
        .nth(col)
        .map_or(limit, |(i, _)| from + i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str, cur: usize) -> Editor {
        Editor {
            text: text.into(),
            cur,
        }
    }

    /// El texto con `|` donde está el cursor.
    fn show(e: &Editor) -> String {
        format!("{}|{}", e.before(), e.after())
    }

    #[test]
    fn escribe_y_borra_donde_esta_el_cursor() {
        let mut e = Editor::default();
        for c in "hola".chars() {
            e.insert(c);
        }
        e.left();
        e.left();
        e.insert('X');
        assert_eq!(show(&e), "hoX|la");
        e.backspace();
        e.delete();
        assert_eq!(show(&e), "ho|a");
        e.right();
        e.right();
        assert_eq!(show(&e), "hoa|");
        e.home();
        e.backspace();
        assert_eq!(show(&e), "|hoa");
    }

    #[test]
    fn los_caracteres_de_varios_bytes_no_rompen_el_cursor() {
        let mut e = ed("ñandú", 0);
        e.end();
        e.left();
        e.backspace();
        assert_eq!(show(&e), "ñan|ú");
        e.kill_word();
        assert_eq!(show(&e), "|ú");
    }

    #[test]
    fn ctrl_u_borra_hasta_el_principio_de_la_linea() {
        let mut e = ed("uno\ndos tres", 8);
        e.kill_line();
        assert_eq!(show(&e), "uno\n|tres");
        e.kill_line();
        assert_eq!(show(&e), "uno|tres");
    }

    #[test]
    fn ctrl_w_borra_la_palabra_anterior() {
        let mut e = ed("cargo test  --all  ", 19);
        e.kill_word();
        assert_eq!(show(&e), "cargo test  |");
        e.kill_word();
        assert_eq!(show(&e), "cargo |");
        // Al principio de una línea se lleva el salto.
        let mut e = ed("a\n  ", 4);
        e.kill_word();
        assert_eq!(show(&e), "a\n|");
        e.kill_word();
        assert_eq!(show(&e), "a|");
    }

    #[test]
    fn home_end_y_flechas_por_linea() {
        let mut e = ed("primera\nla dos\nx", 11);
        e.home();
        assert_eq!(show(&e), "primera\n|la dos\nx");
        e.end();
        assert_eq!(show(&e), "primera\nla dos|\nx");
        assert!(e.up());
        assert_eq!(show(&e), "primer|a\nla dos\nx");
        assert!(!e.up());
        assert!(e.down());
        assert!(e.down());
        assert_eq!(show(&e), "primera\nla dos\nx|");
        assert!(!e.down());
        assert_eq!(e.lines(), 3);
    }

    #[test]
    fn filas_y_cursor_en_la_caja() {
        let e = ed("abcdef\ngh", 9);
        let (rows, cursor) = e.rows(4);
        assert_eq!(rows, ["abcd", "ef", "gh"]);
        assert_eq!(cursor, (2, 2));
        let e = ed("abcd", 4);
        assert_eq!(e.rows(4), (vec!["abcd".into(), String::new()], (1, 0)));
        let e = ed("ab", 1);
        assert_eq!(e.rows(4).1, (0, 1));
    }

    #[test]
    fn alt_flechas_saltan_palabras() {
        let mut e = Editor::default();
        e.set("uno  dos tres");
        e.word_left();
        assert_eq!(e.parts(), ("uno  dos ", "tres"));
        e.word_left();
        e.word_left();
        assert_eq!(e.parts(), ("", "uno  dos tres"));
        e.word_left();
        assert_eq!(e.parts().0, "");
        e.word_right();
        assert_eq!(e.parts(), ("uno", "  dos tres"));
        e.word_right();
        assert_eq!(e.parts(), ("uno  dos", " tres"));
    }
}
