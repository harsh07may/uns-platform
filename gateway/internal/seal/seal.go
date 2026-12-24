// Package seal opens device passwords.
//
// Somebody types a password into the console. The control API encrypts it with
// a key made on the first start and stores and publishes only that. A runtime
// has the same key and opens it when it connects to the device, so the
// password is never on the broker, in the database, in a backup or in a log.
//
// engine/crates/control/src/seal.rs is the other half, and
// testdata/seal-vectors.json holds the two together.
package seal

import (
	"crypto/aes"
	"crypto/cipher"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"strings"
)

// prefix names the scheme: AES-256-GCM, a 12-byte nonce before the ciphertext.
const prefix = "v1."

// purpose is authenticated with every password, so that something else ever
// encrypted with this key could not be passed off as one.
const purpose = "uns device password"

// Key opens passwords. The zero Key opens none and says so.
type Key struct{ aead cipher.AEAD }

// Load reads the key. A file that is not there is not an error: a runtime
// without one still reads every device that needs no stored password.
func Load(path string) (Key, error) {
	b, err := os.ReadFile(path)
	if errors.Is(err, fs.ErrNotExist) {
		return Key{}, nil
	}
	if err != nil {
		return Key{}, fmt.Errorf("read the password key: %w", err)
	}
	return Parse(string(b))
}

// Parse reads a key written as 64 hexadecimal digits.
func Parse(s string) (Key, error) {
	raw, err := hex.DecodeString(strings.TrimSpace(s))
	if err != nil || len(raw) != 32 {
		return Key{}, errors.New("the password key is not 64 hexadecimal digits")
	}
	block, err := aes.NewCipher(raw)
	if err != nil {
		return Key{}, err
	}
	aead, err := cipher.NewGCM(block)
	return Key{aead}, err
}

func (k Key) open(sealed string) (string, error) {
	if k.aead == nil {
		return "", errors.New("this runtime has no key to open stored passwords with")
	}
	body, ok := strings.CutPrefix(sealed, prefix)
	b, err := base64.StdEncoding.DecodeString(body)
	if !ok || err != nil || len(b) < k.aead.NonceSize() {
		return "", errors.New("the stored password is not in a form this runtime knows")
	}
	nonce, text := b[:k.aead.NonceSize()], b[k.aead.NonceSize():]
	plain, err := k.aead.Open(nil, nonce, text, []byte(purpose))
	if err != nil {
		return "", errors.New("the stored password was made with another key; type it again")
	}
	return string(plain), nil
}

// Password is the one a connection is to use: the stored one, or else the one
// in the environment variable it names. Empty when it has neither.
func (k Key) Password(sealed, env *string) (string, error) {
	if sealed != nil && *sealed != "" {
		return k.open(*sealed)
	}
	if env == nil || strings.TrimSpace(*env) == "" {
		return "", nil
	}
	v := os.Getenv(*env)
	if v == "" {
		return "", fmt.Errorf("password_env names %q, which is not set in this gateway's environment", *env)
	}
	return v, nil
}
