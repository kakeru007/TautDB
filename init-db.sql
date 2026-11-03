-- ==============================================================================
-- Inisialisasi 1 Database Tunggal (`iac`) untuk MariaDB 10.11 LTS & Laravel 13
-- Menggabungkan seluruh 23 database dari all_databases_2026-10-27.sql ke `iac`
-- ==============================================================================

SET NAMES utf8mb4;
SET FOREIGN_KEY_CHECKS=0;
DROP DATABASE IF EXISTS `iac_acc`;
DROP DATABASE IF EXISTS `iac_agr`;
DROP DATABASE IF EXISTS `iac_agro`;
DROP DATABASE IF EXISTS `iac_che`;
DROP DATABASE IF EXISTS `iac_clog`;
DROP DATABASE IF EXISTS `iac_doc`;
DROP DATABASE IF EXISTS `iac_edp`;
DROP DATABASE IF EXISTS `iac_evap`;
DROP DATABASE IF EXISTS `iac_gaf`;
DROP DATABASE IF EXISTS `iac_hrd`;
DROP DATABASE IF EXISTS `iac_lab`;
DROP DATABASE IF EXISTS `iac_mka`;
DROP DATABASE IF EXISTS `iac_mkt`;
DROP DATABASE IF EXISTS `iac_mpc`;
DROP DATABASE IF EXISTS `iac_produksi`;
DROP DATABASE IF EXISTS `iac_tbg`;
DROP DATABASE IF EXISTS `iac_tts`;
DROP DATABASE IF EXISTS `iac_utl`;
DROP DATABASE IF EXISTS `koperasi0726`;
DROP DATABASE IF EXISTS `koperasi0826`;
DROP DATABASE IF EXISTS `koperasi1026`;
DROP DATABASE IF EXISTS `wilayah`;

CREATE DATABASE IF NOT EXISTS `iac` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
